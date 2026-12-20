// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Glyphs write-back: merge a saved UFO working copy into the original `.glyphs` file or
//! `.glyphspackage` folder.
//!
//! Each master maps to the working-copy UFO that [`super::glyphs_import`] named for it.
//! Width, anchors and shapes are compared separately with the UFO projection of the Glyphs layer.
//! A spacing edit leaves the original path, component and anchor records intact.
//! New glyphs are added and deliberately deleted imported glyphs are removed; glyphs
//! skipped by the original import remain untouched, tracked separately from the working set.
//! Unicode values, kerning groups and kerning follow the working copy when they changed.
//! The rest of the file is kept as glyphslib reads it; Glyphs 2 width-only edits preserve the original format.
//!
//! # Known gaps
//!
//! Basic alpha support; see also the shared gaps in [`super::foreign`] and what the import
//! does not read in [`super::glyphs_import`].
//!
//! - Single `.glyphs` files and `.glyphspackage` records preserve original formatting, key order,
//!   and untouched glyph/layer bytes via span patching.
//!   Glyphs 2 single files preserve Glyphs 2 format for width, point, anchor, component-translation,
//!   kerning, and feature edits; structural changes outside the Glyphs 2 schema upgrade to Glyphs 3.
//!   Packages retain unchanged files byte for byte.
//! - UFO object identifiers bind edited points to native node data and path attributes.
//!   Ambiguous topology edits stop write-back and leave the UFO working copy available.
//!   Layers with hints require the original point and shape order.
//! - Changed component transforms are decomposed into position, angle, scale and horizontal slant.
//!   Unchanged transforms and smart placement values are retained.
//! - Kerning groups come from the first master. Vertical kerning is not read or written.
//! - Right-to-left kerning is written back to `kerningRTL`.
//!   A pair keeps the table it came from; a new pair goes to `kerningRTL` when both of its
//!   sides are right-to-left glyphs of the original file, by the rule of
//!   [`super::glyphs_import`], or groups with such a glyph, and to `kerningLTR` otherwise.
//!   A glyph that is new in the working copy is a left-to-right glyph.
//!   Glyphs 2 packages use a single kerning table for both directions.
//! - Glyphs 2 packages support width, point, anchor, component translation, kerning and
//!   feature edits. The staged import must match the entire edit before publication.
//! - Feature edits can update inline classes, prefixes and features that follow Glyphs record order.
//!   Existing external records can receive code edits when the package keeps layout code in files.
//! - Master ascenders, descenders, cap heights, x-heights and italic angles are merged.
//! - Guarded Designspace saves merge axes, named instances, brace layers and bracket substitutions.
//!   Ambiguous source identities or unsupported rules stop publication and retain the working copy.
//! - Shared versions and name fields and per-master OpenType vertical metrics are merged.
//!   Instance slots retain original Glyphs metadata and order across deletion and undo.
//! - Export flags, production names, supported GDEF categories and vertical advances are merged.
//! - A new master layer copies the first layer in the file as a template.
//! - Written files have not yet been opened in Glyphs itself.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use glyphslib::common::{Attributes, NodeType};
use glyphslib::glyphs3::{
    Anchor, Component, Glyph, Glyphs3, Layer, Node, Path as GlyphsPath, Shape,
};
use glyphslib::{Font as GlyphsFont, Plist};

use crate::font::model::smart_components::{SMART_COMPONENT_VALUES_KEY, SmartComponentValues};

use super::foreign::{WorkingSource, same_anchors, same_shapes};
use super::glyphs_import::{
    BracketAlternate, PROJECTED_LAYER_PREFIX, background_layer_to_norad, bracket_alternates,
    glyph_metadata, has_background_content, is_backup_layer, kern_name, layer_to_norad,
    master_ufo_name, projected_layer, rtl_kern_name, rtl_kerning_glyphs, ufo_kerning,
    upgrade_source,
};

/// Write `original` with the working copy's edits merged in, at `stage`.
pub fn write_back(original: &Path, sources: &[WorkingSource], stage: &Path) -> Result<(), String> {
    write_back_document(original, sources, None, stage)
}

pub(super) fn write_back_document(
    original: &Path,
    sources: &[WorkingSource],
    designspace: Option<&norad::designspace::DesignSpaceDocument>,
    stage: &Path,
) -> Result<(), String> {
    let mut external_features = false;
    let mut external_updates = Vec::new();
    let loaded = if original.is_dir() {
        let mut entries = crate::font::project::read_glyphspackage(original)?;
        let mut paths = entries
            .keys()
            .filter(|path| external_feature_record(path))
            .cloned()
            .collect::<Vec<_>>();
        paths.sort_unstable();
        external_features = !paths.is_empty();
        if external_features {
            let GlyphsFont::Glyphs3(projected) = upgrade_source(
                GlyphsFont::load_package_entries(&entries).map_err(|error| error.to_string())?,
            ) else {
                return Err("Glyphs upgrade did not yield a Glyphs 3 font".into());
            };
            let before = super::glyphs_import::feature_text(&projected);
            if let Some(text) = edited_feature_text(sources, &before)? {
                external_updates =
                    edit_external_feature_records(projected, &entries, &paths, text)?;
            }
            for path in paths {
                entries.remove(&path);
            }
        }
        GlyphsFont::load_package_entries(&entries)
    } else {
        super::glyphs_codec::parse(&std::fs::read_to_string(original).map_err(|e| e.to_string())?)
    }
    .map_err(|error| format!("{}: {error}", original.display()))?;
    let native = matches!(loaded, GlyphsFont::Glyphs3(_));
    let legacy_package = match &loaded {
        GlyphsFont::Glyphs2(font) if original.is_dir() => Some(font.clone()),
        _ => None,
    };
    let legacy_single = match &loaded {
        GlyphsFont::Glyphs2(font) if !original.is_dir() => Some(font.clone()),
        _ => None,
    };
    let GlyphsFont::Glyphs3(mut font) = upgrade_source(loaded) else {
        return Err("Glyphs upgrade did not yield a Glyphs 3 font".into());
    };
    let mut baseline = font.clone();
    let mut changes = merge_sources(&mut font, sources, designspace, legacy_package.is_none())?;
    if let Some(document) = designspace {
        changes.designspace = merge_designspace(&mut font, document)?;
        for (i, axis) in document.axes.iter().enumerate() {
            let sparse = document
                .sources
                .iter()
                .filter(|s| s.layer.is_some())
                .filter_map(|s| {
                    s.location
                        .iter()
                        .find(|d| d.name == axis.name)?
                        .xvalue
                        .map(narrow)
                });
            let mapping = super::glyphs_import::axis_mapping(&font, i);
            let (min, default, max) = super::glyphs_import::axis_limits(&font, i, sparse, &mapping);
            if (Some(min), default, Some(max))
                != (
                    axis.minimum.map(narrow),
                    narrow(axis.default),
                    axis.maximum.map(narrow),
                )
            {
                return Err(format!(
                    "{} limits require a matching Glyphs master, origin, sparse location or virtual master",
                    axis.name
                ));
            }
        }
    }
    if !external_features {
        let before = super::glyphs_import::feature_text(&font);
        if let Some(text) = edited_feature_text(sources, &before)? {
            merge_feature_records(&mut font, text)?;
            changes.features = true;
        }
    }
    if !native && !original.is_dir() {
        let mut width_check = baseline.clone();
        if write_legacy_widths(original, stage, &mut width_check, &font)? {
            return Ok(());
        }
        if let Some(legacy) = legacy_single
            && patch_legacy_single_file(original, stage, legacy, &font, &changes)?
        {
            return Ok(());
        }
    }
    if native && !original.is_dir() {
        save_single_file(original, stage, baseline, font, &changes)?;
        return validate_staged_axes(stage);
    }
    if let Some(legacy) = legacy_package {
        restore_unchanged_package_files(original, stage, None)?;
        patch_legacy_package(stage, legacy, &font, &changes)?;
        verify_legacy_package(stage, &font)?;
    } else {
        GlyphsFont::Glyphs3(font)
            .save(stage)
            .map_err(|error| format!("{}: {error}", stage.display()))?;
        end_with_newlines(stage)?;
        if original.is_dir() {
            baseline
                .glyphs
                .retain(|glyph| changes.glyphs.contains(&glyph.name));
            preserve_package_records(original, stage, baseline, &changes)?;
            restore_unchanged_package_files(original, stage, Some(&changes))?;
        }
    }
    for (relative, code) in external_updates {
        let path = stage.join(relative);
        std::fs::write(&path, code).map_err(|error| format!("{}: {error}", path.display()))?;
    }
    validate_staged_axes(stage)
}

fn project_legacy_glyphs2(font: glyphslib::glyphs2::Glyphs2) -> Result<Plist, String> {
    fn records<'a>(record: &'a mut Plist, key: &str) -> &'a mut [Plist] {
        if let Plist::Dictionary(fields) = record
            && let Some(Plist::Array(items)) = fields.get_mut(key)
        {
            return items;
        }
        &mut []
    }
    let text = GlyphsFont::Glyphs2(font)
        .to_string()
        .map_err(|e| e.to_string())?;
    let mut raw = Plist::parse(&text).map_err(|e| e.to_string())?;
    // The shared Feature serializer uses the Glyphs 3 spelling.
    for feature in records(&mut raw, "features") {
        if let Plist::Dictionary(fields) = feature
            && let Some(tag) = fields.remove("tag")
        {
            fields.insert("name".into(), tag);
        }
    }
    // glyphslib 0.4.1 wraps each legacy node string in a one-element array.
    // Remove this workaround once its Glyphs 2 writer emits bare strings.
    for glyph in records(&mut raw, "glyphs") {
        for layer in records(glyph, "layers") {
            for path in records(layer, "paths") {
                for node in records(path, "nodes") {
                    if let Plist::Array(items) = node
                        && let [Plist::String(value)] = items.as_slice()
                    {
                        *node = Plist::String(value.clone());
                    }
                }
            }
        }
    }
    Ok(raw)
}

/// Patch a single-file Glyphs 2 source in place for edits representable in the Glyphs 2 schema
/// (widths, node coordinates, anchors, component translations, kerning, and features), avoiding
/// a noisy Glyphs 2 to Glyphs 3 upgrade. Returns `Ok(false)` to fall back to upgrading when an
/// edit changes topology or metadata outside the Glyphs 2 projection.
fn patch_legacy_single_file(
    original: &Path,
    stage: &Path,
    mut legacy: glyphslib::glyphs2::Glyphs2,
    edited: &Glyphs3,
    changes: &Changes,
) -> Result<bool, String> {
    if changes.glyph_set
        || changes.designspace
        || changes.master_metrics
        || !edited.kerning_rtl.is_empty()
    {
        return Ok(false);
    }
    legacy.glyphs.retain(|g| changes.glyphs.contains(&g.name));
    let mut before = project_legacy_glyphs2(legacy.clone())?;
    legacy.kerning.clone_from(&edited.kerning);
    legacy.features.clone_from(&edited.features);
    legacy.feature_prefixes.clone_from(&edited.feature_prefixes);
    legacy.classes.clone_from(&edited.classes);
    for glyph in &mut legacy.glyphs {
        let Some(updated) = edited.glyphs.iter().find(|g| g.name == glyph.name) else {
            return Ok(false);
        };
        if glyph.layers.len() != updated.layers.len() {
            return Ok(false);
        }
        for (layer, new) in glyph.layers.iter_mut().zip(&updated.layers) {
            layer.width = new.width;
            layer.anchors = new
                .anchors
                .iter()
                .map(|a| glyphslib::glyphs2::Anchor {
                    name: a.name.clone(),
                    position: a.pos,
                })
                .collect();
            let mut paths = layer.paths.iter_mut();
            let mut components = layer.components.iter_mut();
            for shape in &new.shapes {
                match shape {
                    Shape::Path(path) => {
                        let Some(old) = paths.next() else {
                            return Ok(false);
                        };
                        if old.nodes.len() != path.nodes.len() {
                            return Ok(false);
                        }
                        for (node, point) in old.nodes.iter_mut().zip(&path.nodes) {
                            node.x = point.x;
                            node.y = point.y;
                        }
                    }
                    Shape::Component(component) => {
                        let Some(old) = components.next() else {
                            return Ok(false);
                        };
                        (old.transform.t_x, old.transform.t_y) = component.position;
                    }
                    Shape::Image(_) | Shape::ShapeGroup(_) => return Ok(false),
                }
            }
            if paths.next().is_some() || components.next().is_some() {
                return Ok(false);
            }
        }
    }
    let mut after = project_legacy_glyphs2(legacy)?;
    let old_glyphs = take_glyphs(&mut before)?;
    let new_glyphs = take_glyphs(&mut after)?;

    let text = std::fs::read_to_string(original).map_err(|e| e.to_string())?;
    let raw_before = Plist::parse(&text).map_err(|e| e.to_string())?;
    let mut raw = raw_before.clone();
    let original_order = match raw.get("glyphs") {
        Some(Plist::Array(items)) => items
            .iter()
            .filter_map(|g| {
                g.get("glyphname")
                    .and_then(Plist::as_str)
                    .map(str::to_owned)
            })
            .collect::<Vec<_>>(),
        _ => return Ok(false),
    };
    let mut records = take_glyphs(&mut raw)?;
    if patch_native_record(&mut raw, &before, &after).is_err() {
        return Ok(false);
    }
    let mut glyphs = Vec::with_capacity(original_order.len());
    for name in original_order {
        let Some(mut record) = records.remove(&name) else {
            return Ok(false);
        };
        if let (Some(prior), Some(next)) = (old_glyphs.get(&name), new_glyphs.get(&name))
            && patch_native_record(&mut record, prior, next).is_err()
        {
            return Ok(false);
        }
        glyphs.push(record);
    }
    let Plist::Dictionary(root) = &mut raw else {
        return Ok(false);
    };
    root.insert("glyphs".into(), Plist::Array(glyphs));
    write_native_record_preserving(&text, stage, &raw_before, &raw)?;
    let Ok(reopened) = GlyphsFont::load(stage) else {
        let _ = std::fs::remove_file(stage);
        return Ok(false);
    };
    if !matches!(upgrade_source(reopened), GlyphsFont::Glyphs3(font) if &font == edited) {
        let _ = std::fs::remove_file(stage);
        return Ok(false);
    }
    Ok(true)
}

// Project only the fields representable in the old schema, then patch the original
// dictionaries so unrelated data survives. The full staged comparison rejects any
// edit this projection cannot express, including unsupported shape topology.
fn patch_legacy_package(
    stage: &Path,
    mut legacy: glyphslib::glyphs2::Glyphs2,
    edited: &Glyphs3,
    changes: &Changes,
) -> Result<(), String> {
    legacy.glyphs.retain(|g| changes.glyphs.contains(&g.name));
    let mut before = project_legacy_glyphs2(legacy.clone())?;
    legacy.kerning.clone_from(&edited.kerning);
    legacy.features.clone_from(&edited.features);
    legacy.feature_prefixes.clone_from(&edited.feature_prefixes);
    legacy.classes.clone_from(&edited.classes);
    for glyph in &mut legacy.glyphs {
        let updated = edited
            .glyphs
            .iter()
            .find(|g| g.name == glyph.name)
            .ok_or("cannot delete a Glyphs 2 package glyph")?;
        for (layer, new) in glyph.layers.iter_mut().zip(&updated.layers) {
            layer.width = new.width;
            layer.anchors = new
                .anchors
                .iter()
                .map(|a| glyphslib::glyphs2::Anchor {
                    name: a.name.clone(),
                    position: a.pos,
                })
                .collect();
            let mut paths = layer.paths.iter_mut();
            let mut components = layer.components.iter_mut();
            for shape in &new.shapes {
                match shape {
                    Shape::Path(path) => {
                        let old = paths.next().ok_or("cannot add a Glyphs 2 path")?;
                        for (node, point) in old.nodes.iter_mut().zip(&path.nodes) {
                            node.x = point.x;
                            node.y = point.y;
                        }
                    }
                    Shape::Component(component) => {
                        let old = components.next().ok_or("cannot add a Glyphs 2 component")?;
                        (old.transform.t_x, old.transform.t_y) = component.position;
                    }
                    Shape::Image(_) | Shape::ShapeGroup(_) => {
                        return Err("unsupported Glyphs 2 shape".into());
                    }
                }
            }
        }
    }
    let mut after = project_legacy_glyphs2(legacy)?;
    let old = take_glyphs(&mut before)?;
    let new = take_glyphs(&mut after)?;
    let patch = |path: &Path, before: &Plist, after: &Plist| -> Result<(), String> {
        if same_native_value(before, after) {
            return Ok(());
        }
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let raw_before = Plist::parse(&text).map_err(|e| e.to_string())?;
        let mut raw = raw_before.clone();
        patch_native_record(&mut raw, before, after)?;
        write_native_record_preserving(&text, path, &raw_before, &raw)
    };
    patch(&stage.join("fontinfo.plist"), &before, &after)?;
    for entry in std::fs::read_dir(stage.join("glyphs")).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.extension().is_none_or(|ext| ext != "glyph") {
            continue;
        }
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let name = glyph_name_in(&text).or_else(|| {
            Plist::parse(&text)
                .ok()?
                .get("glyphname")?
                .as_str()
                .map(str::to_owned)
        });
        if let Some(name) = name
            && let (Some(prior), Some(next)) = (old.get(&name), new.get(&name))
        {
            patch(&path, prior, next)?;
        }
    }
    Ok(())
}

// A Glyphs 2 reader may silently ignore newer fields alongside legacy paths or kerning.
// Compare the actual import projection before replacing the original package.
fn verify_legacy_package(stage: &Path, expected: &Glyphs3) -> Result<(), String> {
    let mut entries = crate::font::project::read_glyphspackage(stage)?;
    // As during merge, compare the inline records separately from external code.
    entries.retain(|path, _| !external_feature_record(path));
    let staged = GlyphsFont::load_package_entries(&entries).map_err(|e| e.to_string())?;
    if !matches!(upgrade_source(staged), GlyphsFont::Glyphs3(font) if &font == expected) {
        return Err(
            "staged Glyphs 2 package did not preserve all edits; original unchanged".into(),
        );
    }
    Ok(())
}

/// Preserve legacy class overrides, feature records and naming on spacing edits.
/// Only use the shared width field if it explains the entire projected change.
fn write_legacy_widths(
    original: &Path,
    stage: &Path,
    expected: &mut Glyphs3,
    after: &Glyphs3,
) -> Result<bool, String> {
    let mut edits = HashMap::new();
    for (old, new) in expected.glyphs.iter_mut().zip(&after.glyphs) {
        for (layer, edited) in old.layers.iter_mut().zip(&new.layers) {
            if layer.width != edited.width {
                layer.width = edited.width;
                edits.insert((old.name.clone(), layer.layer_id.clone()), layer.width);
            }
        }
    }
    if edits.is_empty() || expected != after {
        return Ok(false);
    }
    let text = std::fs::read_to_string(original).map_err(|e| e.to_string())?;
    let raw_before = Plist::parse(&text).map_err(|e| e.to_string())?;
    let mut raw = raw_before.clone();
    let Plist::Dictionary(root) = &mut raw else {
        return Err("missing Glyphs dictionary".into());
    };
    let Some(Plist::Array(glyphs)) = root.get_mut("glyphs") else {
        return Err("missing glyph records".into());
    };
    for glyph in glyphs {
        let Plist::Dictionary(fields) = glyph else {
            continue;
        };
        let Some(name) = fields
            .get("glyphname")
            .and_then(Plist::as_str)
            .map(str::to_owned)
        else {
            continue;
        };
        let Some(Plist::Array(layers)) = fields.get_mut("layers") else {
            continue;
        };
        for layer in layers {
            let Plist::Dictionary(fields) = layer else {
                continue;
            };
            if let Some(id) = fields.get("layerId").and_then(Plist::as_str)
                && let Some(width) = edits.remove(&(name.clone(), id.to_owned()))
            {
                fields.insert("width".into(), Plist::Float(f64::from(width)));
            }
        }
    }
    if !edits.is_empty() {
        return Err("cannot identify every edited Glyphs 2 layer".into());
    }
    write_native_record_preserving(&text, stage, &raw_before, &raw)?;
    let reopened = GlyphsFont::load(stage).map_err(|e| e.to_string())?;
    if !matches!(upgrade_source(reopened), GlyphsFont::Glyphs3(font) if &font == after) {
        return Err("staged Glyphs 2 width edit changed other records".into());
    }
    Ok(true)
}

/// Inspect the serialized coordinates before the staged source can replace the original.
/// A reader that ignores trailing values can otherwise reopen a document rejected by fontc.
fn validate_staged_axes(stage: &Path) -> Result<(), String> {
    let staged = if stage.is_dir() {
        GlyphsFont::load(stage)
    } else {
        super::glyphs_codec::parse(&std::fs::read_to_string(stage).map_err(|e| e.to_string())?)
    }
    .map_err(|e| format!("cannot reopen staged Glyphs source: {e}"))?;
    // Packages keep untouched Glyphs 2 fontinfo records. Validate those using the
    // same design coordinates as import, without upgrading the files on disk.
    let staged = if stage.is_dir() {
        upgrade_source(staged)
    } else {
        staged
    };
    let GlyphsFont::Glyphs3(font) = staged else {
        return Err("expected a Glyphs 3 document after saving".into());
    };
    let count = font.axes.len();
    let check = |kind: &str, name: &str, values: &[f32]| {
        if values.len() != count || values.iter().any(|x| !x.is_finite()) {
            return Err(format!(
                "Glyphs {kind} {name} needs {count} finite axis coordinates, found {values:?}"
            ));
        }
        Ok(())
    };
    for master in &font.masters {
        check("master", &master.id, &master.axes_values)?;
    }
    for instance in &font.instances {
        // Variable export recipes can omit a location entirely.
        if super::glyphs_import::projected_instance(instance) || !instance.axes_values.is_empty() {
            check("instance", &instance.name, &instance.axes_values)?;
        }
    }
    Ok(())
}

fn merge_designspace(
    font: &mut Glyphs3,
    document: &norad::designspace::DesignSpaceDocument,
) -> Result<bool, String> {
    use super::glyphs_import::{INSTANCE_RECORDS, INSTANCE_SLOT, projected_instance};
    use glyphslib::glyphs3::Instance;

    let mut changed = merge_axes(font, document)?;
    let axis_names: Vec<_> = document
        .axes
        .iter()
        .map(|axis| axis.name.as_str())
        .collect();
    let Some(snapshot) = document
        .lib
        .get(INSTANCE_RECORDS)
        .and_then(plist::Value::as_string)
    else {
        let native: Vec<_> = font
            .instances
            .iter()
            .enumerate()
            .filter(|(_, instance)| projected_instance(instance))
            .collect();
        let matches_native = native.len() == document.instances.len()
            && native
                .iter()
                .zip(&document.instances)
                .all(|((slot, instance), edited)| {
                    edited
                        .lib
                        .get(INSTANCE_SLOT)
                        .and_then(plist::Value::as_unsigned_integer)
                        .and_then(|value| usize::try_from(value).ok())
                        == Some(*slot)
                        && edited.stylename.as_ref().or(edited.name.as_ref())
                            == Some(&instance.name)
                        && design_location(&axis_names, &edited.location).is_ok_and(|location| {
                            location.iter().enumerate().all(|(i, value)| {
                                instance.axes_values.get(i).copied().unwrap_or_default() == *value
                            })
                        })
                });
        if !matches_native {
            return Err(
                "instance edits need a lossless opening snapshot of the native Glyphs records"
                    .into(),
            );
        }
        return Ok(changed);
    };
    let original: Vec<Instance> = serde_json::from_str(snapshot)
        .map_err(|e| format!("invalid original Glyphs instances: {e}"))?;
    let mut by_slot = BTreeMap::new();
    let mut additions = Vec::new();
    for edited in &document.instances {
        if !edited.lib.contains_key(INSTANCE_SLOT) {
            if !edited.lib.is_empty()
                || edited.filename.is_some()
                || edited.stylemapfamilyname.is_some()
                || edited.stylemapstylename.is_some()
                || edited.postscriptfontname.is_some()
                || edited
                    .familyname
                    .as_ref()
                    .is_some_and(|family| family != &font.family_name)
            {
                return Err("a new Glyphs instance with independent naming, files or lib fields cannot be represented by a style and location".into());
            }
            let name = edited
                .stylename
                .as_ref()
                .or(edited.name.as_ref())
                .filter(|name| !name.trim().is_empty())
                .ok_or("a new Glyphs instance needs a style name")?;
            let location = design_location(&axis_names, &edited.location)?;
            additions.push(Instance {
                exports: true,
                name: name.clone(),
                axes_values: location,
                ..Default::default()
            });
            continue;
        }
        let slot = edited
            .lib
            .get(INSTANCE_SLOT)
            .and_then(plist::Value::as_unsigned_integer)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&idx| original.get(idx).is_some_and(projected_instance))
            .ok_or("a Designspace instance has no matching original Glyphs instance")?;
        if by_slot.insert(slot, edited).is_some() {
            return Err("multiple Designspace instances refer to the same Glyphs instance".into());
        }
    }

    // Native records that were never projected remain at their original positions.
    let mut instances = Vec::with_capacity(original.len());
    for (slot, mut instance) in original.into_iter().enumerate() {
        if projected_instance(&instance) {
            let Some(edited) = by_slot.remove(&slot) else {
                continue;
            };
            if let Some(name) = edited.stylename.as_ref().or(edited.name.as_ref()) {
                instance.name.clone_from(name);
            }
            for (index, &axis_name) in axis_names.iter().enumerate() {
                let dimension = edited
                    .location
                    .iter()
                    .find(|dimension| dimension.name == axis_name)
                    .ok_or_else(|| {
                        format!(
                            "Glyphs instance {} has no {axis_name} location",
                            instance.name
                        )
                    })?;
                let value = narrow(
                    dimension
                        .xvalue
                        .filter(|value| value.is_finite())
                        .filter(|_| dimension.yvalue.is_none() && dimension.uservalue.is_none())
                        .ok_or_else(|| {
                            format!(
                                "Glyphs instance {} needs a design coordinate on {axis_name}",
                                instance.name
                            )
                        })?,
                );
                if instance.axes_values.get(index).copied().unwrap_or_default() != value {
                    if instance.axes_values.len() <= index {
                        instance.axes_values.resize(index + 1, 0.0);
                    }
                    instance.axes_values[index] = value;
                }
            }
        }
        instances.push(instance);
    }
    instances.extend(additions);
    if instances != font.instances {
        font.instances = instances;
        changed = true;
    }
    Ok(changed)
}

fn merge_axes(
    font: &mut Glyphs3,
    document: &norad::designspace::DesignSpaceDocument,
) -> Result<bool, String> {
    use super::glyphs_import::axis_mapping;
    let original_count = font.axes.len();
    if original_count > document.axes.len()
        || !font
            .axes
            .iter()
            .zip(&document.axes)
            .all(|(native, working)| native.tag == working.tag)
    {
        return Err("removing, reordering or retagging native Glyphs axes requires remapping positional layer data".into());
    }
    let axes: Vec<_> = document
        .axes
        .iter()
        .map(|axis| axis.name.as_str())
        .collect();
    let mut changed = false;
    let names: Vec<_> = font
        .masters
        .iter()
        .map(|master| master_ufo_name(font, master))
        .collect();
    let mut map_edits = Vec::new();
    for (index, working) in document.axes.iter().enumerate() {
        if working.values.is_some() || !working.label_names.is_empty() {
            return Err(format!(
                "{} has discrete or localized Designspace fields outside the Glyphs projection",
                working.name
            ));
        }
        if index == font.axes.len() {
            font.axes.push(glyphslib::glyphs3::Axis {
                tag: working.tag.clone(),
                name: working.name.clone(),
                ..Default::default()
            });
            changed = true;
        }
        let old_map = axis_mapping(font, index);
        let axis = &mut font.axes[index];
        if axis.name != working.name {
            let named_parameters = font
                .custom_parameters
                .iter()
                .chain(font.masters.iter().flat_map(|m| &m.custom_parameters))
                .chain(font.instances.iter().flat_map(|i| &i.custom_parameters));
            if named_parameters
                .into_iter()
                .any(|p| matches!(p.name.as_str(), "Axis Location" | "Virtual Master"))
            {
                return Err(format!(
                    "renaming {} requires updating name-based Glyphs custom parameters",
                    axis.name
                ));
            }
            axis.name.clone_from(&working.name);
            changed = true;
        }
        changed |= axis.hidden != working.hidden;
        axis.hidden = working.hidden;
        let requested: Vec<_> = working
            .map
            .iter()
            .flatten()
            .map(|pair| (narrow(pair.input), narrow(pair.output)))
            .collect();
        if old_map != requested {
            if requested
                .iter()
                .any(|(u, d)| !u.is_finite() || !d.is_finite())
                || requested
                    .windows(2)
                    .any(|w| w[0].0 >= w[1].0 || w[0].1 >= w[1].1)
            {
                return Err(format!(
                    "{} needs a strictly increasing Glyphs axis map",
                    working.name
                ));
            }
            map_edits.push((axis.tag.clone(), requested));
        }
    }
    for (master, filename) in font.masters.iter_mut().zip(&names) {
        let working = document
            .sources
            .iter()
            .find(|s| s.layer.is_none() && s.filename == *filename)
            .ok_or_else(|| format!("missing full source {filename}"))?;
        for (i, value) in design_location(&axes, &working.location)?
            .into_iter()
            .enumerate()
        {
            if master.axes_values.get(i).copied().unwrap_or_default() != value
                || i >= original_count
            {
                master
                    .axes_values
                    .resize(master.axes_values.len().max(i + 1), 0.);
                master.axes_values[i] = value;
                changed = true;
            }
        }
    }
    if font
        .masters
        .iter()
        .zip(&names)
        .any(|(master, before)| master_ufo_name(font, master) != *before)
    {
        return Err(
            "an unnamed Glyphs master's coordinate edit would change its working-copy filename"
                .into(),
        );
    }
    if !map_edits.is_empty() {
        let slot = font
            .custom_parameters
            .iter()
            .position(|p| !p.disabled && p.name == "Axis Mappings");
        let mut mappings = if let Some(i) = slot {
            font.custom_parameters[i]
                .value
                .as_dict()
                .ok_or("malformed Glyphs Axis Mappings")?
                .clone()
        } else {
            // A global Axis Mappings parameter takes priority over Axis Location in Glyphs.
            font.axes
                .iter()
                .enumerate()
                .filter_map(|(i, axis)| {
                    let mapping = axis_mapping(font, i);
                    (!mapping.is_empty())
                        .then(|| (axis.tag.clone().into(), axis_map_value(&mapping)))
                })
                .collect()
        };
        for (tag, map) in map_edits {
            mappings.insert(tag.into(), axis_map_value(&map));
        }
        let value = Plist::Dictionary(mappings);
        if let Some(i) = slot {
            font.custom_parameters[i].value = value;
        } else {
            font.custom_parameters
                .push(glyphslib::common::CustomParameter {
                    name: "Axis Mappings".into(),
                    value,
                    disabled: false,
                });
        }
        changed = true;
    }
    Ok(changed)
}

fn axis_map_value(map: &[(f32, f32)]) -> Plist {
    Plist::Dictionary(
        map.iter()
            .map(|(user, design)| (user.to_string().into(), f64::from(*design).into()))
            .collect(),
    )
}

fn design_location(
    axis_names: &[&str],
    location: &[norad::designspace::Dimension],
) -> Result<Vec<f32>, String> {
    if location.len() != axis_names.len() {
        return Err("a Glyphs location needs one design coordinate per axis".into());
    }
    axis_names
        .iter()
        .map(|name| {
            location
                .iter()
                .find(|dimension| {
                    dimension.name == *name
                        && dimension.yvalue.is_none()
                        && dimension.uservalue.is_none()
                })
                .and_then(|dimension| dimension.xvalue)
                .filter(|value| value.is_finite())
                .map(narrow)
                .ok_or_else(|| format!("missing finite Glyphs design coordinate for {name}"))
        })
        .collect()
}

fn external_feature_record(path: &str) -> bool {
    path.strip_prefix("features/")
        .is_some_and(|leaf| !leaf.contains('/') && leaf.ends_with(".fea"))
}

fn edit_external_feature_records(
    mut font: Glyphs3,
    entries: &HashMap<String, String>,
    paths: &[String],
    text: &str,
) -> Result<Vec<(String, String)>, String> {
    // The reader appends external records to each list in sorted filename order.
    let keys = |font: &Glyphs3| {
        (
            font.classes
                .iter()
                .filter(|record| !record.disabled)
                .map(|record| record.name.clone())
                .collect::<Vec<_>>(),
            font.feature_prefixes
                .iter()
                .filter(|record| !record.disabled)
                .map(|record| record.name.clone())
                .collect::<Vec<_>>(),
            font.features
                .iter()
                .filter(|record| !record.disabled)
                .map(|record| record.tag.clone())
                .collect::<Vec<_>>(),
        )
    };
    let original = keys(&font);
    if original.0.len() + original.1.len() + original.2.len() != paths.len() {
        return Err("edited features in a mixed inline and external Glyphs package remain in the UFO working copy".into());
    }
    merge_feature_records(&mut font, text)?;
    if keys(&font) != original {
        return Err("adding, removing or reordering external Glyphs feature records requires editing the package".into());
    }

    let mut classes = font.classes.iter().filter(|record| !record.disabled);
    let mut prefixes = font
        .feature_prefixes
        .iter()
        .filter(|record| !record.disabled);
    let mut features = font.features.iter().filter(|record| !record.disabled);
    let mut updates = Vec::new();
    for path in paths {
        let leaf = path
            .strip_prefix("features/")
            .expect("validated feature path");
        let code = match leaf.as_bytes().first() {
            Some(b'@') => classes.next().map(|record| record.code.as_str()),
            Some(b'_') => prefixes.next().map(|record| record.code.as_str()),
            _ => features.next().map(|record| record.code.as_str()),
        }
        .ok_or("external Glyphs feature record list does not match its package files")?;
        if code != entries[path] {
            updates.push((path.clone(), format!("{}\n", code.trim_end())));
        }
    }
    Ok(updates)
}

fn edited_feature_text<'a>(
    sources: &'a [WorkingSource],
    before: &str,
) -> Result<Option<&'a str>, String> {
    let mut changed = sources
        .iter()
        .map(|source| source.font.features.trim())
        .filter(|text| *text != before.trim());
    let first = changed.next();
    if changed.any(|text| Some(text) != first) {
        return Err("Glyphs write-back needs one shared feature program across the masters".into());
    }
    Ok(first)
}

fn merge_feature_records(font: &mut Glyphs3, text: &str) -> Result<(), String> {
    use fea_rs::{
        Kind, NodeOrToken,
        parse::{SourceLoadError, parse_root},
    };
    use glyphslib::common::{Feature, FeatureClass, FeaturePrefix};
    use std::sync::Arc;

    // Glyphs records can contain native constructs outside fea-rs's grammar.
    // When the original projection is unchanged, parse only complete new feature blocks.
    // Require a line boundary so appending to an unterminated comment cannot change its meaning.
    let previous = super::glyphs_import::feature_text(font);
    let suffix = text
        .trim_start()
        .strip_prefix(previous.trim())
        .filter(|rest| !previous.trim().is_empty() && rest.starts_with(['\n', '\r']))
        .map(str::trim_start)
        .filter(|rest| rest.split_whitespace().next() == Some("feature"));
    let text = suffix.unwrap_or(text);

    let root = Path::new("features.fea");
    let source: Arc<str> = text.into();
    let (tree, diagnostics) = parse_root(
        root.into(),
        None,
        Box::new(move |path: &Path| {
            if path == root {
                Ok(source.clone())
            } else {
                Err(SourceLoadError::new(
                    path.to_path_buf(),
                    std::io::Error::other("include files cannot be written back to Glyphs"),
                ))
            }
        }),
    )
    .map_err(|error| error.to_string())?;
    if diagnostics.has_errors() {
        return Err(
            "invalid feature program; edited features remain in the UFO working copy".into(),
        );
    }

    let mut classes = Vec::new();
    let mut features = Vec::new();
    let mut prefix_start = 0;
    let mut prefix_end = text.len();
    let mut last_kind = 0;
    for item in tree.root().iter_children() {
        if suffix.is_some() && !matches!(item.kind(), Kind::FeatureNode | Kind::Whitespace) {
            return Err(
                "only complete feature blocks can be appended to native Glyphs records".into(),
            );
        }
        let kind = match item.kind() {
            Kind::GlyphClassDefNode => 0,
            Kind::FeatureNode => 2,
            Kind::Comment | Kind::Whitespace | Kind::Backslash => continue,
            _ => 1,
        };
        if kind < last_kind {
            return Err(
                "edited feature records must keep classes, prefixes and features in Glyphs order"
                    .into(),
            );
        }
        if kind == 0 {
            prefix_start = item.range().end;
        } else if kind == 2 && last_kind != 2 {
            prefix_end = item.range().start;
        }
        last_kind = kind;
        if kind == 1 {
            continue;
        }
        let node = item.as_node().ok_or("missing feature record")?;
        let (open, close, name_kind) = if kind == 0 {
            (Kind::LSquare, Kind::RSquare, Kind::NamedGlyphClass)
        } else {
            (Kind::LBrace, Kind::RBrace, Kind::Tag)
        };
        let mut children = node.iter_children();
        let name = children
            .find(|part| part.kind() == name_kind)
            .and_then(NodeOrToken::token_text)
            .ok_or("missing feature record name")?;
        let start = node
            .iter_tokens()
            .find(|part| part.kind == open)
            .ok_or("unsupported feature record body")?
            .range()
            .end;
        let end = node
            .iter_tokens()
            .filter(|part| part.kind == close)
            .last()
            .ok_or("unclosed feature record")?
            .range()
            .start;
        let code = text
            .get(start..end)
            .ok_or("invalid feature record range")?
            .trim()
            .to_owned();
        if kind == 0 {
            let name = name.trim_start_matches('@');
            let mut record = font
                .classes
                .iter()
                .find(|record| record.name == name && !record.disabled)
                .cloned()
                .unwrap_or_else(|| FeatureClass {
                    name: name.to_owned(),
                    ..Default::default()
                });
            if record.code.trim() != code {
                record.code = code;
                record.automatic = false;
            }
            classes.push(record);
        } else if suffix.is_some() {
            if node
                .iter_children()
                .any(|part| part.kind() == Kind::UseExtensionKw)
            {
                return Err(
                    "Glyphs feature records cannot represent useExtension on a feature block"
                        .into(),
                );
            }
            features.push(Feature {
                tag: name.to_owned(),
                code,
                ..Default::default()
            });
        } else {
            let occurrence = features
                .iter()
                .filter(|record: &&Feature| record.tag == name)
                .count();
            let mut record = font
                .features
                .iter()
                .filter(|record| record.tag == name && !record.disabled)
                .nth(occurrence)
                .cloned()
                .unwrap_or_else(|| Feature {
                    tag: name.to_owned(),
                    ..Default::default()
                });
            if record.code.trim() != code {
                record.code = code;
                record.automatic = false;
            }
            features.push(record);
        }
    }
    if suffix.is_some() {
        font.features.extend(features);
        return Ok(());
    }
    let prefix_text = text[prefix_start..prefix_end].trim();
    let before_prefixes = font
        .feature_prefixes
        .iter()
        .filter(|record| !record.disabled)
        .map(|record| record.code.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if before_prefixes.trim() != prefix_text {
        let mut active = font
            .feature_prefixes
            .iter()
            .filter(|record| !record.disabled);
        let first = active.next().cloned();
        if active.next().is_some() {
            return Err(
                "cannot assign the edited feature program to multiple Glyphs prefixes".into(),
            );
        }
        font.feature_prefixes.retain(|record| record.disabled);
        if !prefix_text.is_empty() {
            let mut record = first.unwrap_or_else(|| FeaturePrefix {
                name: "Runebender".into(),
                ..Default::default()
            });
            record.automatic = false;
            record.code = prefix_text.into();
            font.feature_prefixes.push(record);
        }
    }
    classes.extend(font.classes.drain(..).filter(|record| record.disabled));
    features.extend(font.features.drain(..).filter(|record| record.disabled));
    font.classes = classes;
    font.features = features;
    Ok(())
}

/// Glyphs ends every file with a newline and glyphslib does not; add it.
fn end_with_newlines(path: &Path) -> Result<(), String> {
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
struct Changes {
    /// Glyphs added or edited.
    glyphs: HashSet<String>,
    /// Whether glyphs were added or removed, which changes `order.plist`.
    glyph_set: bool,
    /// Whether kerning changed, which lives in `fontinfo.plist`.
    kerning: bool,
    features: bool,
    master_metrics: bool,
    designspace: bool,
}

/// Patch the native Glyphs 3 file with the difference between two typed projections.
/// Only serialize glyphs that changed, matching them by name rather than by array index.
/// The native records retain unmodeled keys and higher precision than the typed projection.
fn save_single_file(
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

fn take_glyphs(value: &mut Plist) -> Result<HashMap<String, Plist>, String> {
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

fn write_native_record_preserving(
    original_text: &str,
    path: &Path,
    before: &Plist,
    after: &Plist,
) -> Result<(), String> {
    let encoded = super::glyphs_codec::patch_native_text(original_text, before, after);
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
fn preserve_package_records(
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

fn same_native_value(left: &Plist, right: &Plist) -> bool {
    super::glyphs_codec::same_native_value(left, right)
}

fn patch_native_record(raw: &mut Plist, before: &Plist, after: &Plist) -> Result<(), String> {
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
fn restore_unchanged_package_files(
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
fn glyph_name_in(text: &str) -> Option<String> {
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

#[cfg(test)]
fn merge(
    font: &mut Glyphs3,
    sources: &[WorkingSource],
    document: Option<&norad::designspace::DesignSpaceDocument>,
) -> Result<Changes, String> {
    merge_sources(font, sources, document, true)
}

fn merge_sources(
    font: &mut Glyphs3,
    sources: &[WorkingSource],
    document: Option<&norad::designspace::DesignSpaceDocument>,
    separate_rtl: bool,
) -> Result<Changes, String> {
    let mut changes = Changes::default();
    let by_file: HashMap<&str, &WorkingSource> = sources
        .iter()
        .map(|source| (source.filename.as_str(), source))
        .collect();
    let masters: Vec<(String, &WorkingSource)> = font
        .masters
        .iter()
        .map(|master| {
            let filename = master_ufo_name(font, master);
            by_file
                .get(filename.as_str())
                .map(|source| (master.id.clone(), *source))
                .ok_or_else(|| format!("the working copy has no {filename}"))
        })
        .collect::<Result<_, _>>()?;
    if masters.len() != sources.len() {
        return Err(
            "the working copy has sources with no Glyphs master; new masters save only as UFO"
                .into(),
        );
    }
    let imported = sources
        .iter()
        .map(|source| {
            super::metadata::lib_keys::read_foreign_glyphs(&source.font).ok_or(
                "the working copy has no imported glyph inventory; reopen the original source",
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(document) = document {
        changes.glyphs = merge_bracket_structure(font, &masters, document)?;
    }
    let original = font.clone();
    changes.master_metrics = merge_master_metrics(font, &masters)?;
    changes.master_metrics |= merge_font_info(font, &masters)?;
    let sparse = sparse_layers(&masters, document)?;
    let brackets = bracket_alternates(&original);
    let alternate_names: HashSet<_> = brackets
        .iter()
        .map(|alternate| alternate.name.as_str())
        .collect();
    let template = original
        .glyphs
        .iter()
        .flat_map(|glyph| glyph.layers.first())
        .next()
        .cloned();

    // The glyph set, in the first master's order, with Unicode values from the first master
    // that has the glyph.
    let mut order: Vec<String> = Vec::new();
    let mut codepoints: HashMap<String, Vec<u32>> = HashMap::new();
    for (_, working) in &masters {
        let layer = working.font.default_layer();
        let listed: Vec<&str> = working
            .font
            .lib
            .get(super::metadata::lib_keys::GLYPH_ORDER_KEY)
            .and_then(plist::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(plist::Value::as_string)
            .collect();
        for name in listed
            .into_iter()
            .chain(layer.iter().map(|glyph| glyph.name().as_str()))
        {
            if alternate_names.contains(name) {
                continue;
            }
            if let Some(glyph) = layer.get_glyph(name)
                && !codepoints.contains_key(name)
            {
                order.push(name.to_owned());
                codepoints.insert(
                    name.to_owned(),
                    glyph.codepoints.iter().map(u32::from).collect(),
                );
            }
        }
    }
    let keep: HashSet<&str> = order.iter().map(String::as_str).collect();
    let count = font.glyphs.len();
    font.glyphs.retain(|glyph| {
        keep.contains(glyph.name.as_str())
            || imported
                .iter()
                .all(|names| names.get(glyph.name.as_str()) == Some(&false))
    });
    changes.glyph_set = font.glyphs.len() != count;

    let metadata_sources = masters
        .iter()
        .map(|(_, working)| {
            crate::font::model::glyph_metadata::UfoSourceGlyphMetadata::decode(&working.font)
                .map_err(|error| error.to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let (first_groups, second_groups) = kerning_groups(&masters[0].1.font);
    // The right-to-left glyphs of the original file, whose groups are the other way round.
    let rtl = rtl_kerning_glyphs(&original);
    for name in &order {
        let index = match font.glyphs.iter().position(|glyph| glyph.name == *name) {
            Some(index) => index,
            None => {
                font.glyphs.push(Glyph {
                    name: name.clone(),
                    export: true,
                    ..Default::default()
                });
                changes.glyph_set = true;
                font.glyphs.len() - 1
            }
        };
        let before = original.glyphs.iter().find(|glyph| glyph.name == *name);
        let glyph = &mut font.glyphs[index];
        let snapshot = glyph.clone();
        if let Some(index) = masters.iter().position(|(_, working)| {
            super::metadata::lib_keys::has_glyphs_metadata_projection(&working.font.lib)
                && working.font.default_layer().get_glyph(name).is_some()
        }) {
            let metadata = metadata_sources[index].glyph(name);
            glyph.export = metadata.exported();
            glyph.production =
                super::metadata::lib_keys::read_production_name(&masters[index].1.font, name);
            if metadata.category() != glyph_metadata(&snapshot).category() {
                use crate::font::model::glyph_metadata::OpenTypeGlyphCategory;
                if glyph
                    .category
                    .as_deref()
                    .is_some_and(|value| matches!(value, "Letter" | "Mark" | "Component"))
                {
                    glyph.category = None;
                }
                if glyph.subcategory.as_deref() == Some("Ligature") {
                    glyph.subcategory = None;
                }
                match metadata.category() {
                    Some(OpenTypeGlyphCategory::Base) => glyph.category = Some("Letter".into()),
                    Some(OpenTypeGlyphCategory::Mark) => glyph.category = Some("Mark".into()),
                    Some(OpenTypeGlyphCategory::Ligature) => {
                        glyph.subcategory = Some("Ligature".into());
                    }
                    Some(OpenTypeGlyphCategory::Component) => {
                        glyph.category = Some("Component".into());
                    }
                    Some(category) => {
                        return Err(format!(
                            "cannot write OpenType category {category:?} for {name} to Glyphs"
                        ));
                    }
                    None => {}
                }
            }
        }
        if glyph.unicode != codepoints[name] {
            glyph.unicode.clone_from(&codepoints[name]);
        }
        let (first, second) = if rtl.contains(name) {
            (&mut glyph.kern_left, &mut glyph.kern_right)
        } else {
            (&mut glyph.kern_right, &mut glyph.kern_left)
        };
        *first = first_groups.get(name).cloned();
        *second = second_groups.get(name).cloned();
        for (master, working) in &masters {
            let Some(edited) = working.font.default_layer().get_glyph(name.as_str()) else {
                continue;
            };
            let position = glyph.layers.iter().position(|layer| {
                layer.layer_id == *master && layer.associated_master_id.is_none()
            });
            let master_index = match position {
                Some(at) => {
                    let imported = before.and_then(|before| {
                        layer_to_norad(&original, before, &glyph.layers[at]).ok()
                    });
                    apply(&mut glyph.layers[at], edited, imported.as_ref())?;
                    at
                }
                None => {
                    let mut layer = blank_layer(
                        template
                            .as_ref()
                            .ok_or("the Glyphs file has no layer to copy")?,
                        master,
                    );
                    apply(&mut layer, edited, None)?;
                    glyph.layers.push(layer);
                    glyph.layers.len() - 1
                }
            };
            sync_background_layer(
                &original,
                before,
                &mut glyph.layers[master_index],
                master,
                name.as_str(),
                working,
                template.as_ref(),
            )?;
            let sparse_layers = sparse.get(master.as_str()).map_or(&[][..], Vec::as_slice);
            sync_backup_layers(
                &original,
                before,
                glyph,
                master,
                working,
                template.as_ref(),
                sparse_layers,
            )?;
            if document.is_some() {
                sync_brace_layers(&original, before, glyph, master, working, sparse_layers)?;
            }
            if let (Some(before), Some(master)) = (
                before,
                original
                    .masters
                    .iter()
                    .find(|candidate| candidate.id == *master),
            ) {
                for layer in &mut glyph.layers {
                    let Some((name, _)) = projected_layer(&original, master, layer) else {
                        continue;
                    };
                    let Some(edited) = working
                        .font
                        .layers
                        .get(&name)
                        .and_then(|layer| layer.get_glyph(glyph.name.as_str()))
                    else {
                        continue;
                    };
                    let imported = layer_to_norad(&original, before, layer).ok();
                    apply(layer, edited, imported.as_ref())?;
                }
            }
        }
        for bracket in brackets
            .iter()
            .filter(|bracket| bracket.glyph.name == *name)
        {
            for (master, working) in &masters {
                let Some(edited) = working.font.get_glyph(bracket.name.as_str()) else {
                    continue;
                };
                apply_bracket_layer(&original, glyph, bracket, master, edited)?;
            }
        }
        if *glyph != snapshot || before.is_none() {
            changes.glyphs.insert(name.clone());
        }
    }

    let groups = &masters[0].1.font.groups;
    // Whether one side of a UFO pair is right to left: a right-to-left glyph, or a group with one.
    let rtl_side = |side: &str| {
        if side.starts_with("public.kern1.") || side.starts_with("public.kern2.") {
            groups
                .get(side)
                .is_some_and(|members| members.iter().any(|member| rtl.contains(member.as_str())))
        } else {
            rtl.contains(side)
        }
    };
    for (master, working) in &masters {
        let imported: BTreeMap<String, BTreeMap<String, f64>> = ufo_kerning(&original, master)
            .unwrap_or_default()
            .into_iter()
            .map(|(left, pairs)| {
                (
                    left,
                    pairs
                        .into_iter()
                        .map(|(right, value)| (right, f64::from(value)))
                        .collect(),
                )
            })
            .collect();
        let keys = |table: Option<&BTreeMap<String, BTreeMap<String, f32>>>,
                    name: fn(&str, bool) -> String| {
            table
                .into_iter()
                .flatten()
                .flat_map(|(left, pairs)| {
                    pairs
                        .keys()
                        .map(move |right| (name(left, true), name(right, false)))
                })
                .collect::<HashSet<(String, String)>>()
        };
        let was_rtl = keys(original.kerning_rtl.get(master), rtl_kern_name);
        let was_ltr = keys(original.kerning.get(master), kern_name);
        let edited: BTreeMap<String, BTreeMap<String, f64>> = working
            .font
            .kerning
            .iter()
            .map(|(left, pairs)| {
                (
                    left.to_string(),
                    pairs
                        .iter()
                        .map(|(right, value)| (right.to_string(), *value))
                        .collect(),
                )
            })
            .collect();
        if imported == edited {
            continue;
        }
        let mut ltr: BTreeMap<String, BTreeMap<String, f32>> = BTreeMap::new();
        let mut rtl_table: BTreeMap<String, BTreeMap<String, f32>> = BTreeMap::new();
        for (left, pairs) in edited {
            for (right, value) in pairs {
                let key = (left.clone(), right.clone());
                let right_to_left = if was_rtl.contains(&key) {
                    true
                } else if was_ltr.contains(&key) {
                    false
                } else {
                    separate_rtl && rtl_side(&left) && rtl_side(&right)
                };
                if right_to_left {
                    rtl_table
                        .entry(glyphs_rtl_side(&left))
                        .or_default()
                        .insert(glyphs_rtl_side(&right), narrow(value));
                } else {
                    ltr.entry(glyphs_side(&left))
                        .or_default()
                        .insert(glyphs_side(&right), narrow(value));
                }
            }
        }
        for (table, values) in [(&mut font.kerning, ltr), (&mut font.kerning_rtl, rtl_table)] {
            if values.is_empty() {
                table.remove(master);
            } else {
                table.insert(master.clone(), values);
            }
        }
        changes.kerning = true;
    }
    Ok(changes)
}

fn shared_info<T: PartialEq>(
    masters: &[(String, &WorkingSource)],
    key: &str,
    read: impl Fn(&norad::FontInfo) -> Option<T>,
) -> Result<Option<T>, String> {
    let value = read(&masters[0].1.font.font_info);
    if masters
        .iter()
        .skip(1)
        .any(|(_, working)| read(&working.font.font_info) != value)
    {
        return Err(format!(
            "Glyphs has one {key} value; the working masters disagree"
        ));
    }
    Ok(value)
}

fn merge_font_info(
    font: &mut Glyphs3,
    masters: &[(String, &WorkingSource)],
) -> Result<bool, String> {
    use glyphslib::glyphs3::{
        LocalizedPropertyKey as L, LocalizedValue, Property, SingularPropertyKey as S,
    };
    let mut changed = false;
    let major = shared_info(masters, "versionMajor", |info| info.version_major)?
        .ok_or("Glyphs needs a major version")?;
    let minor = shared_info(masters, "versionMinor", |info| info.version_minor)?
        .ok_or("Glyphs needs a minor version")?;
    let minor =
        i32::try_from(minor).map_err(|_| "versionMinor exceeds the Glyphs integer range")?;
    changed |= major != font.version.major || minor != font.version.minor.max(0);
    font.version.major = major;
    if minor != font.version.minor.max(0) {
        font.version.minor = minor;
    }

    type ReadText = fn(&norad::FontInfo) -> Option<String>;
    let fields: [(_, _, _, ReadText); 4] = [
        ("copyright", Some(L::Copyrights), None, |i| {
            i.copyright.clone()
        }),
        ("designer", Some(L::Designers), Some(S::Designer), |i| {
            i.open_type_name_designer.clone()
        }),
        (
            "manufacturer",
            Some(L::Manufacturers),
            Some(S::Manufacturer),
            |i| i.open_type_name_manufacturer.clone(),
        ),
        ("license URL", None, Some(S::LicenseUrl), |i| {
            i.open_type_name_license_url.clone()
        }),
    ];
    for (name, localized, singular, read) in fields {
        let edited = shared_info(masters, name, read)?;
        // Import prefers the last nonempty localized record, then the first singular record.
        let slot = font.properties.iter().rposition(|p| matches!(p, Property::LocalizedProperty{key, values} if Some(*key) == localized && !values.is_empty()))
            .or_else(|| font.properties.iter().position(|p| matches!(p, Property::SingularProperty{key, ..} if Some(*key) == singular)));
        if let Some(slot) = slot {
            match &mut font.properties[slot] {
                Property::LocalizedProperty { values, .. } => {
                    let default = values.iter().position(|v| v.language == "dflt");
                    if edited.as_ref() == Some(&values[default.unwrap_or(0)].value) {
                        continue;
                    }
                    let Some(value) = edited else {
                        return Err(format!(
                            "removing localized Glyphs {name} needs an explicit language edit"
                        ));
                    };
                    if let Some(i) = default {
                        values[i].value = value;
                    } else {
                        values.push(LocalizedValue {
                            language: "dflt".into(),
                            value,
                        });
                    }
                }
                Property::SingularProperty { value, .. } => {
                    if edited.as_ref() == Some(value) {
                        continue;
                    }
                    if let Some(new) = edited {
                        *value = new;
                    } else {
                        if font.properties.iter().skip(slot+1).any(|p| matches!(p, Property::SingularProperty{key,..} if Some(*key) == singular)) {
                            return Err(format!("removing the first Glyphs {name} would expose another value"));
                        }
                        font.properties.remove(slot);
                    }
                }
                Property::Junk(_) => unreachable!("only projected property kinds match"),
            }
        } else if let Some(value) = edited {
            let property = if let Some(key) = singular {
                Property::singular(key, value)
            } else {
                Property::localized_with_default(
                    localized.expect("field has a localized key"),
                    value,
                )
            };
            font.properties.push(property);
        } else {
            continue;
        }
        changed = true;
    }

    type ReadNumber = fn(&norad::FontInfo) -> Option<i64>;
    let fields: [(&str, ReadNumber); 8] = [
        ("typoAscender", |i| {
            i.open_type_os2_typo_ascender.map(i64::from)
        }),
        ("typoDescender", |i| {
            i.open_type_os2_typo_descender.map(i64::from)
        }),
        ("typoLineGap", |i| {
            i.open_type_os2_typo_line_gap.map(i64::from)
        }),
        ("hheaAscender", |i| i.open_type_hhea_ascender.map(i64::from)),
        ("hheaDescender", |i| {
            i.open_type_hhea_descender.map(i64::from)
        }),
        ("hheaLineGap", |i| i.open_type_hhea_line_gap.map(i64::from)),
        ("winAscent", |i| i.open_type_os2_win_ascent.map(i64::from)),
        ("winDescent", |i| i.open_type_os2_win_descent.map(i64::from)),
    ];
    for (name, read) in fields {
        changed |= merge_parameter(
            font,
            masters,
            name,
            read,
            |value| {
                value
                    .and_then(Plist::as_i64)
                    .map(|v| super::glyphs_import::projected_metric(name, v))
            },
            Into::into,
        )?;
    }
    changed |= merge_parameter(
        font,
        masters,
        "vendorID",
        |info| info.open_type_os2_vendor_id.clone(),
        |value| value.and_then(Plist::as_str).map(str::to_owned),
        Into::into,
    )?;
    if masters.iter().any(|(_, source)| {
        source
            .font
            .font_info
            .open_type_os2_selection
            .iter()
            .flatten()
            .any(|bit| *bit != 7)
    }) {
        return Err("only the USE_TYPO_METRICS selection bit is projected from Glyphs".into());
    }
    changed |= merge_parameter(
        font,
        masters,
        "panose",
        |info| {
            info.open_type_os2_panose.map(|p| {
                [
                    p.family_type,
                    p.serif_style,
                    p.weight,
                    p.proportion,
                    p.contrast,
                    p.stroke_variation,
                    p.arm_style,
                    p.letterform,
                    p.midline,
                    p.x_height,
                ]
            })
        },
        |value| value.and_then(super::glyphs_import::projected_panose),
        |values| {
            Plist::Array(
                values
                    .into_iter()
                    .map(|v| Plist::Integer(v.into()))
                    .collect(),
            )
        },
    )?;
    changed |= merge_parameter(
        font,
        masters,
        "isFixedPitch",
        |info| info.postscript_is_fixed_pitch,
        |value| value.map(super::glyphs_import::parameter_flag),
        |value| i64::from(value).into(),
    )?;
    changed |= merge_parameter(
        font,
        masters,
        "Use Typo Metrics",
        |info| {
            Some(
                info.open_type_os2_selection
                    .as_ref()
                    .is_some_and(|bits| bits.contains(&7)),
            )
        },
        |value| Some(value.is_some_and(super::glyphs_import::parameter_flag)),
        |value| i64::from(value).into(),
    )?;
    if masters.iter().any(|(_, source)| {
        source
            .font
            .font_info
            .open_type_os2_type
            .iter()
            .flatten()
            .any(|bit| *bit > 15)
    }) {
        return Err(
            "Glyphs embedding restrictions need OS/2 bits in the range 0 through 15".into(),
        );
    }
    changed |= merge_parameter(
        font,
        masters,
        "fsType",
        |info| {
            info.open_type_os2_type
                .as_ref()
                .map(|bits| bits.iter().copied().map(i64::from).collect::<Vec<_>>())
        },
        |value| value.map(super::glyphs_import::embedding_bits),
        |bits| Plist::Array(bits.into_iter().map(Into::into).collect()),
    )?;
    Ok(changed)
}

fn merge_parameter<T: PartialEq>(
    font: &mut Glyphs3,
    masters: &[(String, &WorkingSource)],
    name: &str,
    read: impl Fn(&norad::FontInfo) -> Option<T>,
    projected: impl Fn(Option<&Plist>) -> Option<T>,
    encode: impl Fn(T) -> Plist,
) -> Result<bool, String> {
    let family = font
        .custom_parameters
        .iter()
        .find(|p| !p.disabled && p.name == name);
    let mut changed = false;
    for (master, (_, working)) in font.masters.iter_mut().zip(masters) {
        let local = master
            .custom_parameters
            .iter()
            .position(|p| !p.disabled && p.name == name);
        let old = local.map(|slot| &master.custom_parameters[slot]).or(family);
        let value = read(&working.font.font_info);
        if value == projected(old.map(|p| &p.value)) {
            continue;
        }
        match (local, value) {
            (Some(slot), Some(value)) => master.custom_parameters[slot].value = encode(value),
            (None, Some(value)) => {
                master
                    .custom_parameters
                    .push(glyphslib::common::CustomParameter {
                        name: name.into(),
                        value: encode(value),
                        disabled: false,
                    });
            }
            (Some(slot), None)
                if family.is_none()
                    && !master
                        .custom_parameters
                        .iter()
                        .skip(slot + 1)
                        .any(|p| !p.disabled && p.name == name) =>
            {
                master.custom_parameters.remove(slot);
            }
            (_, None) => {
                return Err(format!(
                    "cannot remove inherited or repeated Glyphs {name} from a single master"
                ));
            }
        }
        changed = true;
    }
    Ok(changed)
}

fn merge_master_metrics(
    font: &mut Glyphs3,
    masters: &[(String, &WorkingSource)],
) -> Result<bool, String> {
    use glyphslib::glyphs3::{Metric, MetricType, MetricValue};

    type ReadMetric = fn(&norad::FontInfo) -> Option<f64>;
    let upm = narrow(f64::from(font.units_per_em));
    let projections: [(MetricType, Option<f32>, ReadMetric); 5] = [
        (MetricType::Ascender, Some(upm * 0.8), |info| info.ascender),
        (MetricType::Descender, Some(-upm * 0.2), |info| {
            info.descender
        }),
        (MetricType::CapHeight, None, |info| info.cap_height),
        (MetricType::XHeight, None, |info| info.x_height),
        (MetricType::ItalicAngle, Some(0.0), |info| {
            Some(-info.italic_angle.unwrap_or_default())
        }),
    ];
    let update = |values: &mut Vec<MetricValue>, slot, metric_type, value: Option<f32>| {
        let value = value.filter(|value| value.is_finite()).ok_or_else(|| {
            format!("Glyphs {metric_type:?} metrics need finite values in every master")
        })?;
        if values.len() < slot {
            return Err(format!(
                "editing the Glyphs {metric_type:?} metric would fill unrelated metric slots"
            ));
        }
        if values.len() == slot {
            values.push(MetricValue::default());
        }
        values[slot].pos = value;
        Ok(())
    };
    let mut changed = false;
    for (metric_type, fallback, read) in projections {
        let slot = font
            .metrics
            .iter()
            .position(|metric| metric.metric_type == Some(metric_type));
        let edits = font
            .masters
            .iter()
            .zip(masters)
            .enumerate()
            .filter_map(|(master_index, (master, (_, working)))| {
                let old = slot
                    .and_then(|slot| master.metric_values.get(slot))
                    .map(|metric| metric.pos)
                    .or(fallback);
                let new = read(&working.font.font_info).map(narrow);
                (old != new).then_some((master_index, new))
            })
            .collect::<Vec<_>>();
        if edits.is_empty() {
            continue;
        }
        let slot = if let Some(slot) = slot {
            slot
        } else {
            let slot = font.metrics.len();
            for (master, (_, working)) in font.masters.iter_mut().zip(masters) {
                let value = read(&working.font.font_info).ok_or_else(|| {
                    format!("a new Glyphs {metric_type:?} metric needs a value in every master")
                })?;
                if master.metric_values.len() <= slot {
                    master
                        .metric_values
                        .resize(slot + 1, MetricValue::default());
                }
                master.metric_values[slot].pos = narrow(value);
            }
            font.metrics.push(Metric {
                metric_type: Some(metric_type),
                ..Default::default()
            });
            slot
        };
        for (master_index, value) in edits {
            update(
                &mut font.masters[master_index].metric_values,
                slot,
                metric_type,
                value,
            )?;
        }
        changed = true;
    }
    Ok(changed)
}

struct SparseLayer {
    name: String,
    location: Vec<f32>,
}

fn sparse_layers(
    masters: &[(String, &WorkingSource)],
    document: Option<&norad::designspace::DesignSpaceDocument>,
) -> Result<HashMap<String, Vec<SparseLayer>>, String> {
    let mut result: HashMap<String, Vec<SparseLayer>> = HashMap::new();
    let Some(document) = document else {
        return Ok(result);
    };
    let axes: Vec<_> = document
        .axes
        .iter()
        .map(|axis| axis.name.as_str())
        .collect();
    for source in &document.sources {
        let Some(name) = &source.layer else {
            continue;
        };
        let (master, working) = masters
            .iter()
            .find(|(_, working)| working.filename == source.filename)
            .ok_or_else(|| format!("sparse layer {name} has no Glyphs master"))?;
        let layer = working
            .font
            .layers
            .get(name)
            .ok_or_else(|| format!("missing sparse UFO layer {name}"))?;
        if layer.name() == working.font.default_layer().name()
            || name.starts_with("com.runebender.glyphs.layer.smart.")
        {
            return Err(format!("cannot convert {name} into a Glyphs brace layer"));
        }
        if layer
            .iter()
            .any(|glyph| working.font.get_glyph(glyph.name().as_str()).is_none())
        {
            return Err(format!("a glyph in {name} has no master layer"));
        }
        let location = design_location(&axes, &source.location)?;
        let layers = result.entry(master.clone()).or_default();
        if layers
            .iter()
            .any(|layer| layer.name == *name || layer.location == location)
        {
            return Err(format!(
                "ambiguous sparse source {name} in {}",
                working.filename
            ));
        }
        layers.push(SparseLayer {
            name: name.clone(),
            location,
        });
    }
    Ok(result)
}

fn sync_brace_layers(
    font: &Glyphs3,
    before: Option<&Glyph>,
    glyph: &mut Glyph,
    master_id: &str,
    working: &WorkingSource,
    sparse: &[SparseLayer],
) -> Result<(), String> {
    let master = font
        .masters
        .iter()
        .find(|master| master.id == master_id)
        .ok_or("unknown Glyphs master")?;
    let mut kept = HashSet::new();
    for descriptor in sparse {
        let Some(edited) = working
            .font
            .layers
            .get(&descriptor.name)
            .and_then(|layer| layer.get_glyph(glyph.name.as_str()))
        else {
            continue;
        };
        let mut matches = glyph.layers.iter().enumerate().filter(|(_, layer)| {
            projected_layer(font, master, layer).is_some_and(|(name, location)| {
                location.is_some()
                    && (name == descriptor.name || location.as_ref() == Some(&descriptor.location))
            }) || (is_backup_layer(layer, master_id)
                && layer.name.as_ref() == Some(&descriptor.name))
        });
        let slot = matches.next().map(|(slot, _)| slot);
        if matches.next().is_some() {
            return Err(format!(
                "ambiguous brace layer {} for {}",
                descriptor.name, glyph.name
            ));
        }
        let slot = if let Some(slot) = slot {
            slot
        } else {
            let template = glyph
                .layers
                .iter()
                .find(|layer| layer.layer_id == master_id)
                .ok_or("missing Glyphs master layer")?;
            let mut layer = blank_layer(template, master_id);
            layer.layer_id = backup_layer_id(master_id, &glyph.name, &descriptor.name);
            if glyph
                .layers
                .iter()
                .any(|existing| existing.layer_id == layer.layer_id)
            {
                return Err(format!("brace layer ID collision for {}", glyph.name));
            }
            layer.associated_master_id = Some(master_id.to_owned());
            glyph.layers.push(layer);
            glyph.layers.len() - 1
        };
        let layer = &mut glyph.layers[slot];
        if !kept.insert(layer.layer_id.clone()) {
            return Err(format!(
                "multiple sparse sources match a Glyphs layer of {}",
                glyph.name
            ));
        }
        let imported = before.and_then(|glyph| layer_to_norad(font, glyph, layer).ok());
        let old = projected_layer(font, master, layer).and_then(|(_, location)| location);
        if old.as_ref() != Some(&descriptor.location) {
            layer.attr.insert(
                "coordinates".into(),
                Plist::Array(
                    descriptor
                        .location
                        .iter()
                        .map(|v| f64::from(*v).into())
                        .collect(),
                ),
            );
        }
        apply(layer, edited, imported.as_ref())?;
    }
    glyph.layers.retain(|layer| {
        kept.contains(&layer.layer_id)
            || projected_layer(font, master, layer).is_none_or(|(_, location)| location.is_none())
            || before.is_none_or(|glyph| layer_to_norad(font, glyph, layer).is_err())
    });
    Ok(())
}

fn merge_bracket_structure(
    font: &mut Glyphs3,
    masters: &[(String, &WorkingSource)],
    document: &norad::designspace::DesignSpaceDocument,
) -> Result<HashSet<String>, String> {
    use super::glyphs_import::AxisBounds;
    let mut wanted = BTreeMap::<String, (String, Vec<AxisBounds>)>::new();
    if !document.rules.rules.is_empty()
        && document.rules.processing != norad::designspace::RuleProcessing::First
    {
        return Err("Glyphs bracket rules need first-pass substitutions".into());
    }
    for rule in &document.rules.rules {
        let ([sub], [set]) = (&rule.substitutions[..], &rule.condition_sets[..]) else {
            return Err(
                "Glyphs bracket layers need one substitution and one condition set per rule".into(),
            );
        };
        let name = sub.with.to_string();
        if !name
            .strip_prefix(sub.name.as_str())
            .and_then(|s| s.strip_prefix(".BRACKET."))
            .is_some_and(|suffix| suffix.parse::<usize>().is_ok())
        {
            return Err(format!(
                "{name} is not a Glyphs bracket alternate of {}",
                sub.name
            ));
        }
        let mut bounds = vec![(None, None); document.axes.len()];
        for condition in &set.conditions {
            let index = document
                .axes
                .iter()
                .position(|axis| axis.name == condition.name)
                .ok_or_else(|| format!("unknown bracket axis {}", condition.name))?;
            if bounds[index] != (None, None)
                || (condition.minimum.is_none() && condition.maximum.is_none())
                || condition
                    .minimum
                    .zip(condition.maximum)
                    .is_some_and(|(lo, hi)| lo > hi)
                || condition
                    .minimum
                    .into_iter()
                    .chain(condition.maximum)
                    .any(|v| !v.is_finite())
            {
                return Err(format!("ambiguous bracket bounds for {name}"));
            }
            bounds[index] = (condition.minimum.map(narrow), condition.maximum.map(narrow));
        }
        while bounds.last() == Some(&(None, None)) {
            bounds.pop();
        }
        if bounds.is_empty()
            || wanted
                .insert(name.clone(), (sub.name.to_string(), bounds))
                .is_some()
        {
            return Err(format!("missing or repeated bracket condition for {name}"));
        }
    }
    let has_original = font.glyphs.iter().any(|glyph| {
        glyph
            .layers
            .iter()
            .any(|layer| layer.associated_master_id.is_some())
    });
    if wanted.is_empty() && !has_original {
        return Ok(HashSet::new());
    }
    let existing: BTreeMap<_, _> = bracket_alternates(font)
        .into_iter()
        .map(|alt| {
            let mut bounds = alt.bounds;
            while bounds.last() == Some(&(None, None)) {
                bounds.pop();
            }
            (
                alt.name,
                (
                    alt.glyph.name.clone(),
                    bounds,
                    alt.layers
                        .into_iter()
                        .map(|(master, layer)| (master.to_owned(), layer.layer_id.clone()))
                        .collect::<BTreeMap<_, _>>(),
                ),
            )
        })
        .collect();
    let mut changed = HashSet::new();
    for (name, (base, bounds, layers)) in &existing {
        let Some(glyph) = font.glyphs.iter_mut().find(|g| g.name == *base) else {
            continue;
        };
        let requested = wanted.get(name);
        if requested.is_some_and(|(b, _)| b != base) {
            return Err(format!(
                "bracket alternate {name} has a different base glyph"
            ));
        }
        if requested.is_none()
            && masters
                .iter()
                .any(|(_, s)| s.font.get_glyph(name).is_some())
        {
            return Err(format!(
                "remove the projected glyph {name} together with its bracket rule"
            ));
        }
        for (master, working) in masters {
            let Some(id) = layers.get(master) else {
                continue;
            };
            if requested.is_none() || working.font.get_glyph(name).is_none() {
                glyph.layers.retain(|layer| layer.layer_id != *id);
                changed.insert(base.clone());
            } else if let Some((_, new_bounds)) = requested
                && bounds != new_bounds
            {
                let layer = glyph
                    .layers
                    .iter_mut()
                    .find(|layer| layer.layer_id == *id)
                    .expect("projected bracket layer");
                layer
                    .attr
                    .insert("axisRules".into(), bracket_rules(new_bounds));
                changed.insert(base.clone());
            }
        }
    }
    for (name, (base, bounds)) in &wanted {
        if existing.contains_key(name) {
            continue;
        }
        let glyph = font
            .glyphs
            .iter_mut()
            .find(|g| g.name == *base)
            .ok_or_else(|| format!("bracket rule has unknown base glyph {base}"))?;
        for (master, working) in masters {
            let Some(edited) = working.font.get_glyph(name) else {
                continue;
            };
            let template = glyph
                .layers
                .iter()
                .find(|layer| layer.layer_id == *master)
                .ok_or_else(|| format!("missing master layer for bracket {name}"))?;
            let mut layer = blank_layer(template, master);
            layer.layer_id = backup_layer_id(master, base, name);
            if glyph
                .layers
                .iter()
                .any(|existing| existing.layer_id == layer.layer_id)
            {
                return Err(format!("duplicate layer ID for {name}"));
            }
            layer.associated_master_id = Some(master.clone());
            layer.attr.insert("axisRules".into(), bracket_rules(bounds));
            apply(&mut layer, edited, None)?;
            glyph.layers.push(layer);
        }
        changed.insert(base.clone());
    }
    // Names are synthetic and derived from native layer order; reject edits that would rebind them.
    if !changed.is_empty() {
        let projected: BTreeMap<_, _> = bracket_alternates(font)
            .into_iter()
            .map(|alt| {
                let mut bounds = alt.bounds;
                while bounds.last() == Some(&(None, None)) {
                    bounds.pop();
                }
                (alt.name, (alt.glyph.name.clone(), bounds))
            })
            .collect();
        if projected != wanted {
            return Err(
                "the bracket edit would change the identity of another projected alternate".into(),
            );
        }
    }
    Ok(changed)
}

fn bracket_rules(bounds: &[super::glyphs_import::AxisBounds]) -> Plist {
    Plist::Array(
        bounds
            .iter()
            .map(|(min, max)| {
                Plist::Dictionary(
                    [("min", min), ("max", max)]
                        .into_iter()
                        .filter_map(|(k, v)| v.map(|v| (k.into(), f64::from(v).into())))
                        .collect(),
                )
            })
            .collect(),
    )
}

fn apply_bracket_layer(
    original: &Glyphs3,
    glyph: &mut Glyph,
    bracket: &BracketAlternate<'_>,
    master: &str,
    edited: &norad::Glyph,
) -> Result<(), String> {
    if let Some(before) = bracket.layers.get(master) {
        if let Some(layer) = glyph
            .layers
            .iter_mut()
            .find(|layer| layer.layer_id == before.layer_id)
        {
            let imported = layer_to_norad(original, bracket.glyph, before).ok();
            apply(layer, edited, imported.as_ref())?;
        }
        return Ok(());
    }
    let Some(fallback) = bracket
        .glyph
        .layers
        .iter()
        .find(|layer| layer.layer_id == master)
    else {
        return Ok(());
    };
    let Some(example) = bracket.layers.values().next() else {
        return Ok(());
    };
    let imported = layer_to_norad(original, bracket.glyph, fallback).ok();
    if imported.as_ref().is_some_and(|imported| {
        imported.width == edited.width
            && imported.height == edited.height
            && same_shapes(imported, edited)
            && same_anchors(imported, edited)
            && imported.lib.get(SMART_COMPONENT_VALUES_KEY)
                == edited.lib.get(SMART_COMPONENT_VALUES_KEY)
    }) {
        return Ok(());
    }
    let mut layer = fallback.clone();
    layer.layer_id = backup_layer_id(master, &glyph.name, &bracket.name);
    layer.associated_master_id = Some(master.to_owned());
    layer.attr.clone_from(&example.attr);
    layer.name.clone_from(&example.name);
    apply(&mut layer, edited, imported.as_ref())?;
    glyph.layers.push(layer);
    Ok(())
}

/// Each glyph's kerning group on each side, from the UFO's `public.kern1` and `public.kern2`.
fn kerning_groups(font: &norad::Font) -> (HashMap<String, String>, HashMap<String, String>) {
    let mut first = HashMap::new();
    let mut second = HashMap::new();
    for (group, members) in &font.groups {
        let (side, name) = match (
            group.as_str().strip_prefix("public.kern1."),
            group.as_str().strip_prefix("public.kern2."),
        ) {
            (Some(name), _) => (&mut first, name),
            (_, Some(name)) => (&mut second, name),
            _ => continue,
        };
        for member in members {
            side.insert(member.to_string(), name.to_owned());
        }
    }
    (first, second)
}

/// One side of a right-to-left pair in Glyphs 3: `public.kern1.x` is `@MMK_R_x` and
/// `public.kern2.y` is `@MMK_L_y`.
fn glyphs_rtl_side(side: &str) -> String {
    if let Some(group) = side.strip_prefix("public.kern1.") {
        format!("@MMK_R_{group}")
    } else if let Some(group) = side.strip_prefix("public.kern2.") {
        format!("@MMK_L_{group}")
    } else {
        side.to_owned()
    }
}

fn glyphs_side(side: &str) -> String {
    if let Some(group) = side.strip_prefix("public.kern1.") {
        format!("@MMK_L_{group}")
    } else if let Some(group) = side.strip_prefix("public.kern2.") {
        format!("@MMK_R_{group}")
    } else {
        side.to_owned()
    }
}

/// Sync the master layer's `background` with the UFO `public.background` (or `background`) layer.
///
/// Unedited backgrounds keep all original Glyphs metadata untouched. Newly added backgrounds are
/// created cleanly, edited backgrounds are merged in place, and cleared backgrounds are removed.
fn sync_background_layer(
    original: &Glyphs3,
    before: Option<&Glyph>,
    master_layer: &mut Layer,
    master: &str,
    glyph_name: &str,
    working: &WorkingSource,
    template: Option<&Layer>,
) -> Result<(), String> {
    let edited_bg = working
        .font
        .layers
        .get("public.background")
        .or_else(|| working.font.layers.get("background"))
        .and_then(|layer| layer.get_glyph(glyph_name));
    let imported_bg = before.and_then(|before_glyph| {
        let before_master = before_glyph
            .layers
            .iter()
            .find(|layer| layer.layer_id == master && layer.associated_master_id.is_none())
            .or_else(|| {
                before_glyph
                    .layers
                    .iter()
                    .find(|layer| layer.layer_id == master)
            })?;
        let bg = before_master.background.as_deref()?;
        has_background_content(bg)
            .then(|| background_layer_to_norad(original, before_glyph, bg).ok())
            .flatten()
    });
    match (edited_bg, imported_bg) {
        (None, None) => Ok(()),
        (None, Some(_)) => {
            master_layer.background = None;
            Ok(())
        }
        (Some(edited), Some(imported)) => {
            if super::foreign::same_drawing(&imported, edited)
                && imported.lib.get(SMART_COMPONENT_VALUES_KEY)
                    == edited.lib.get(SMART_COMPONENT_VALUES_KEY)
                && imported
                    .contours
                    .iter()
                    .zip(&edited.contours)
                    .all(|(old, new)| old.identifier().is_none() || old == new)
            {
                return Ok(());
            }
            let bg = match master_layer.background.as_deref_mut() {
                Some(existing) => existing,
                None => {
                    let Some(template) = template else {
                        return Ok(());
                    };
                    master_layer.background = Some(Box::new(blank_layer(template, "")));
                    master_layer
                        .background
                        .as_deref_mut()
                        .expect("just inserted background layer")
                }
            };
            apply(bg, edited, Some(&imported))
        }
        (Some(edited), None) => {
            let Some(template) = template else {
                return Ok(());
            };
            let mut bg = blank_layer(template, "");
            apply(&mut bg, edited, None)?;
            master_layer.background = Some(Box::new(bg));
            Ok(())
        }
    }
}

/// Make the glyph's backup layers of `master` match the working UFO's extra layers: a layer
/// drawn differently is rebuilt, a new UFO layer is added under the master, and a backup layer
/// the UFO no longer has is removed. The background and proposal layers are not backup layers.
fn sync_backup_layers(
    original: &Glyphs3,
    before: Option<&Glyph>,
    glyph: &mut Glyph,
    master: &str,
    working: &WorkingSource,
    template: Option<&Layer>,
    sparse: &[SparseLayer],
) -> Result<(), String> {
    use super::metadata::lib_keys::read_glyphs_backup_layer;

    let name = glyph.name.clone();
    let default_name = working.font.default_layer().name().to_string();
    let reserved = |name: &str| {
        name == default_name
            || sparse.iter().any(|s| s.name == name)
            || name == "public.background"
            || name.eq_ignore_ascii_case("background")
            || name.starts_with("com.runebender.proposal.")
            || name.starts_with(PROJECTED_LAYER_PREFIX)
            || name.starts_with(['{', '[', ']'])
    };
    let edits: Vec<_> = working
        .font
        .layers
        .iter()
        .filter_map(|layer| {
            let layer_name = layer.name().as_str();
            if reserved(layer_name) {
                return None;
            }
            let glyph = layer.get_glyph(name.as_str())?;
            Some((
                layer_name,
                glyph,
                read_glyphs_backup_layer(glyph, layer_name, master),
            ))
        })
        .collect();
    let identified: HashSet<_> = edits
        .iter()
        .filter_map(|(_, _, identity)| identity.map(|(id, _)| id))
        .collect();
    let mut kept = HashSet::new();
    for (layer_name, edited, identity) in edits {
        let position = glyph.layers.iter().position(|layer| {
            is_backup_layer(layer, master)
                && identity.map_or_else(
                    || {
                        !identified.contains(layer.layer_id.as_str())
                            && layer.name.as_deref() == Some(layer_name)
                    },
                    |(id, _)| layer.layer_id == id,
                )
        });
        match position {
            Some(at) => {
                let imported = before
                    .and_then(|before| layer_to_norad(original, before, &glyph.layers[at]).ok());
                apply(&mut glyph.layers[at], edited, imported.as_ref())?;
                kept.insert(glyph.layers[at].layer_id.clone());
            }
            None => {
                let Some(template) = template else {
                    continue;
                };
                let mut layer = blank_layer(template, master);
                let (id, original_name) = identity.map_or_else(
                    || (backup_layer_id(master, &name, layer_name), layer_name),
                    |(id, name)| (id.to_owned(), name),
                );
                kept.insert(id.clone());
                layer.layer_id = id;
                layer.associated_master_id = Some(master.to_owned());
                layer.name = Some(original_name.to_owned());
                apply(&mut layer, edited, None)?;
                glyph.layers.push(layer);
            }
        }
    }
    // A backup layer that was read on open and is gone from the UFO was deleted.
    glyph.layers.retain(|layer| {
        !is_backup_layer(layer, master)
            || layer.name.as_deref().is_some_and(reserved)
            || kept.contains(&layer.layer_id)
            || before.is_none_or(|before| layer_to_norad(original, before, layer).is_err())
    });
    Ok(())
}

/// A stable identifier for a new backup layer, in the form Glyphs uses for layer ids.
fn backup_layer_id(master: &str, glyph: &str, layer: &str) -> String {
    use sha2::{Digest as _, Sha256};
    let digest = Sha256::digest(format!("{master}\n{glyph}\n{layer}").as_bytes());
    let hex: String = digest
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02X}"))
        .collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// A copy of `template` with nothing drawn, as the master layer for `master`.
fn blank_layer(template: &Layer, master: &str) -> Layer {
    let mut layer = template.clone();
    layer.anchors.clear();
    layer.annotations.clear();
    layer.associated_master_id = None;
    layer.attr = BTreeMap::default();
    layer.background = None;
    layer.background_image = None;
    layer.color = None;
    layer.guides.clear();
    layer.hints.clear();
    layer.layer_id = master.to_owned();
    layer.metric_bottom = None;
    layer.metric_left = None;
    layer.metric_right = None;
    layer.metric_top = None;
    layer.metric_vert_origin = None;
    layer.metric_vert_width = None;
    layer.metric_width = None;
    layer.name = None;
    layer.part_selection.clear();
    layer.shapes.clear();
    layer.user_data = BTreeMap::default();
    layer.vert_origin = None;
    layer.vert_width = None;
    layer.width = 0.0;
    layer
}

fn has_node_metadata(node: &Node) -> bool {
    node.user_data.is_some()
        || node.hoi.is_some()
        || node.locked
        || node.tangent
        || node.orientation != glyphslib::common::Orientation::default()
}

/// Give the working copy identities only where the native layer has records to protect.
/// Glyphs has no persistent point IDs.
/// After a rotation, a second save projects the rotated native file again.
/// Numbering nodes within each distinct set of native attributes makes the same IDs resolve
/// to equivalent records regardless of where that contour now starts.
/// Hints reference positions, so hinted paths instead require the original order throughout.
pub(super) fn identify_path(
    path: &GlyphsPath,
    index: usize,
    hinted: bool,
    contour: &mut norad::Contour,
) -> Result<(), String> {
    use sha2::{Digest as _, Sha256};

    if !hinted && path.attr.is_empty() && !path.nodes.iter().any(has_node_metadata) {
        return Ok(());
    }
    let id = |value: &str| norad::Identifier::new(value).map_err(|e| e.to_string());
    let prefix = format!("rb.path.{index}");
    contour.replace_identifier(id(&prefix)?);
    let mut counts = HashMap::new();
    for (slot, point) in contour.points.iter_mut().enumerate() {
        let node = &path.nodes[native_slot(path, slot)];
        let group = if !hinted && path.closed && has_node_metadata(node) {
            let bytes = serde_json::to_vec(&(
                &node.user_data,
                &node.hoi,
                node.locked,
                node.tangent,
                node.orientation,
            ))
            .map_err(|e| format!("cannot identify Glyphs node attributes: {e}"))?;
            format!("{:x}", Sha256::digest(bytes))
        } else {
            String::new()
        };
        let count = counts.entry(group.clone()).or_insert(0_usize);
        point.replace_identifier(id(&format!("{prefix}.{count}.{group}"))?);
        *count += 1;
    }
    Ok(())
}

/// The start node of a closed contour is last in Glyphs and first in the UFO.
fn native_slot(path: &GlyphsPath, slot: usize) -> usize {
    if path.closed {
        slot.checked_sub(1).unwrap_or(path.nodes.len() - 1)
    } else {
        slot
    }
}

fn reconcile_paths(
    layer: &Layer,
    glyph: &norad::Glyph,
    imported: Option<&norad::Glyph>,
) -> Result<Vec<Shape>, String> {
    let hinted = !layer.hints.is_empty();
    if hinted
        && imported.is_none_or(|old| {
            old.contours.len() != glyph.contours.len()
                || !old
                    .components
                    .iter()
                    .map(|c| &c.base)
                    .eq(glyph.components.iter().map(|c| &c.base))
        })
    {
        return Err("cannot preserve hints after changing the layer's shapes".into());
    }
    let mut paths = Vec::new();
    for shape in &layer.shapes {
        let Shape::Path(path) = shape else {
            continue;
        };
        if path.nodes.is_empty() {
            // The importer omits empty paths. Keep them in the native shape stream.
            continue;
        }
        let index = paths.len();
        let before = imported.and_then(|g| g.contours.get(index));
        let edited = glyph.contours.get(index);
        if hinted || !path.attr.is_empty() || path.nodes.iter().any(has_node_metadata) {
            let field = if hinted {
                "hints"
            } else if path.nodes.iter().any(has_node_metadata) {
                "node userData or attributes"
            } else {
                "path attributes"
            };
            let error = || {
                format!(
                    "cannot preserve {field} on path {index} after a change to topology or point identities"
                )
            };
            let (before, edited) = before.zip(edited).ok_or_else(error)?;
            if before.identifier().is_none()
                || before.identifier() != edited.identifier()
                || before.points.len() != edited.points.len()
                || before.is_closed() != edited.is_closed()
            {
                return Err(error());
            }
            let mut records: HashMap<_, _> = before
                .points
                .iter()
                .enumerate()
                .filter_map(|(slot, point)| Some((point.identifier()?, slot)))
                .collect();
            let mut nodes = Vec::with_capacity(path.nodes.len());
            for (slot, point) in edited.points.iter().enumerate() {
                let old = point
                    .identifier()
                    .and_then(|id| records.remove(id))
                    .ok_or_else(error)?;
                let projected = &before.points[old];
                if ((hinted || !path.closed) && old != slot)
                    || (hinted && point.typ != projected.typ)
                {
                    return Err(error());
                }
                let mut node = path.nodes[native_slot(path, old)].clone();
                node.x = narrow(point.x);
                node.y = narrow(point.y);
                if point.typ != projected.typ || point.smooth != projected.smooth {
                    node.node_type = node_type(point.typ, point.smooth);
                }
                nodes.push(node);
            }
            if path.closed {
                nodes.rotate_left(1);
            }
            paths.push(Shape::Path(GlyphsPath {
                attr: path.attr.clone(),
                closed: path.closed,
                nodes,
            }));
        } else if let Some(edited) = edited {
            paths.push(if Some(edited) == before {
                Shape::Path(path.clone())
            } else {
                new_path(edited)
            });
        } else {
            // Continue checking later native paths for records an edit would orphan.
            paths.push(Shape::Path(path.clone()));
        }
    }
    paths.truncate(glyph.contours.len());
    paths.extend(glyph.contours.iter().skip(paths.len()).map(new_path));
    Ok(paths)
}

fn new_path(contour: &norad::Contour) -> Shape {
    let closed = contour.is_closed();
    let mut nodes: Vec<Node> = contour
        .points
        .iter()
        .map(|point| Node {
            x: narrow(point.x),
            y: narrow(point.y),
            node_type: node_type(point.typ, point.smooth),
            user_data: None,
            tangent: false,
            locked: false,
            orientation: glyphslib::common::Orientation::default(),
            hoi: None,
        })
        .collect();
    if closed && !nodes.is_empty() {
        nodes.rotate_left(1);
    }
    Shape::Path(GlyphsPath {
        attr: BTreeMap::default(),
        closed,
        nodes,
    })
}

/// Apply the fields the UFO can express without rebuilding unrelated Glyphs records.
fn apply(
    layer: &mut Layer,
    glyph: &norad::Glyph,
    imported: Option<&norad::Glyph>,
) -> Result<(), String> {
    layer.width = narrow(glyph.width);
    if imported.map_or(0.0, |old| old.height) != glyph.height {
        layer.vert_width = Some(narrow(glyph.height));
    }
    for (lib_key, target) in [
        (
            crate::font::model::glyph_metadata::LEFT_METRICS_KEY,
            &mut layer.metric_left,
        ),
        (
            crate::font::model::glyph_metadata::RIGHT_METRICS_KEY,
            &mut layer.metric_right,
        ),
        (
            crate::font::model::glyph_metadata::WIDTH_METRICS_KEY,
            &mut layer.metric_width,
        ),
    ] {
        let edited_key = glyph.lib.get(lib_key).and_then(plist::Value::as_string);
        let imported_key = imported
            .and_then(|old| old.lib.get(lib_key))
            .and_then(plist::Value::as_string);
        if edited_key != imported_key {
            *target = edited_key.map(ToOwned::to_owned);
        }
    }
    if imported.is_none_or(|old| !same_anchors(old, glyph)) {
        let mut previous = std::mem::take(&mut layer.anchors);
        layer.anchors = glyph
            .anchors
            .iter()
            .map(|anchor| {
                let name = anchor.name.as_ref().map_or("", norad::Name::as_str);
                let pos = (narrow(anchor.x), narrow(anchor.y));
                if let Some(index) = previous.iter().position(|old| old.name == name) {
                    let mut record = previous.remove(index);
                    record.pos = pos;
                    record
                } else {
                    Anchor {
                        locked: false,
                        name: name.to_owned(),
                        orientation: glyphslib::common::Orientation::default(),
                        pos,
                        attr: Attributes::default(),
                    }
                }
            })
            .collect();
    }
    if imported.is_some_and(|old| {
        same_shapes(old, glyph)
            && old.lib.get(SMART_COMPONENT_VALUES_KEY) == glyph.lib.get(SMART_COMPONENT_VALUES_KEY)
            && old
                .contours
                .iter()
                .zip(&glyph.contours)
                .all(|(before, after)| before.identifier().is_none() || before == after)
    }) {
        return Ok(());
    }
    let paths = reconcile_paths(layer, glyph, imported)
        .map_err(|error| format!("glyph {}, layer {}: {error}", glyph.name(), layer.layer_id))?;
    let previous = std::mem::take(&mut layer.shapes);
    let mut original_components: Vec<_> = previous
        .iter()
        .filter_map(|shape| {
            if let Shape::Component(component) = shape {
                Some(component)
            } else {
                None
            }
        })
        .enumerate()
        .collect();
    let component_order: Vec<_> = (0..glyph.components.len()).collect();
    let values = glyph
        .lib
        .get(SMART_COMPONENT_VALUES_KEY)
        .and_then(|values| SmartComponentValues::from_plist(values, &component_order).ok());
    let components = glyph
        .components
        .iter()
        .enumerate()
        .map(|(ordinal, component)| {
            let original = original_components
                .iter()
                .position(|(_, old)| old.component_glyph == component.base.as_str())
                .map(|index| original_components.remove(index));
            let mut record =
                original.map_or_else(Component::default, |(_, original)| original.clone());
            record.component_glyph = component.base.to_string();
            let preserve_transform = original
                .and_then(|(index, _)| imported?.components.get(index))
                .is_some_and(|before| before.transform == component.transform);
            if values.is_some()
                || imported.is_some_and(|old| old.lib.contains_key(SMART_COMPONENT_VALUES_KEY))
            {
                record.smart_component_location = values
                    .as_ref()
                    .and_then(|v| v.get(ordinal))
                    .into_iter()
                    .flat_map(|values| {
                        values.source().keys().filter_map(|axis| {
                            values
                                .value(axis)
                                .map(|value| (axis.clone(), narrow(value)))
                        })
                    })
                    .collect();
            }
            if preserve_transform {
                return Shape::Component(record);
            }
            let t = component.transform;
            let (angle, scale, slant) = if t.xy_scale == 0.0 && t.yx_scale == 0.0 {
                (0.0, (t.x_scale, t.y_scale), 0.0)
            } else {
                // The import composes rotate, then scale, then slant; undo it in that order.
                let angle = t.xy_scale.atan2(t.x_scale);
                let (sin, cos) = angle.sin_cos();
                let scale_x = t.x_scale.hypot(t.xy_scale);
                let scale_y = cos * t.y_scale - sin * t.yx_scale;
                let shear = (cos * t.yx_scale + sin * t.y_scale) / scale_x;
                (
                    angle.to_degrees(),
                    (scale_x, scale_y),
                    shear.atan().to_degrees(),
                )
            };
            record.position = (narrow(t.x_offset), narrow(t.y_offset));
            record.angle = narrow(angle);
            record.scale = (narrow(scale.0), narrow(scale.1));
            record.slant = (narrow(slant), 0.0);
            Shape::Component(record)
        });
    let mut paths = paths.into_iter();
    let mut components = components;
    let mut shapes = Vec::new();
    for original in &previous {
        match original {
            Shape::Path(path) if path.nodes.is_empty() => shapes.push(original.clone()),
            Shape::Path(_) => shapes.extend(paths.next()),
            Shape::Component(_) => shapes.extend(components.next()),
            Shape::Image(_) | Shape::ShapeGroup(_) => shapes.push(original.clone()),
        }
    }
    shapes.extend(paths);
    shapes.extend(components);
    layer.shapes = shapes;
    Ok(())
}

/// A coordinate in the single precision the Glyphs format stores.
#[expect(
    clippy::cast_possible_truncation,
    reason = "Glyphs files store coordinates and values as single-precision floats"
)]
fn narrow(value: f64) -> f32 {
    value as f32
}

fn node_type(typ: norad::PointType, smooth: bool) -> NodeType {
    match (typ, smooth) {
        (norad::PointType::OffCurve, _) => NodeType::OffCurve,
        (norad::PointType::Curve, false) => NodeType::Curve,
        (norad::PointType::Curve, true) => NodeType::CurveSmooth,
        (norad::PointType::QCurve, false) => NodeType::QCurve,
        (norad::PointType::QCurve, true) => NodeType::QCurveSmooth,
        (_, false) => NodeType::Line,
        (_, true) => NodeType::LineSmooth,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edited_feature_program_preserves_unchanged_glyphs_records() {
        let mut font = Glyphs3::default();
        let before = "@Letters = [A B];
languagesystem DFLT dflt;
feature liga { sub A B by AB; } liga;";
        merge_feature_records(&mut font, before).unwrap();
        font.classes[0].automatic = true;
        font.feature_prefixes[0].automatic = true;
        font.features[0].automatic = true;

        let after = before.replace("by AB", "by A_B");
        merge_feature_records(&mut font, &after).unwrap();

        assert!(font.classes[0].automatic);
        assert!(font.feature_prefixes[0].automatic);
        assert!(!font.features[0].automatic);
        assert_eq!(font.features[0].code, "sub A B by A_B;");
    }

    #[test]
    fn appended_features_preserve_native_program_and_validate_every_new_block() {
        use glyphslib::common::{Feature, FeaturePrefix};

        let mut font = Glyphs3::default();
        font.feature_prefixes.push(FeaturePrefix {
            name: "Native".into(),
            code: "include(external.fea);".into(),
            ..Default::default()
        });
        font.features.push(Feature {
            tag: "dist".into(),
            code: "pos ka-deva 10;".into(),
            automatic: true,
            notes: Some("Retain this feature".into()),
            ..Default::default()
        });
        font.features.push(Feature {
            disabled: true,
            tag: "dist".into(),
            ..Default::default()
        });
        let original = font.clone();
        let before = super::super::glyphs_import::feature_text(&font);
        let first = format!("{before}\nfeature RBqa {{ pos alef-ar 7; }} RBqa;");
        for invalid in [
            format!("{first}\nfeature dist {{ pos ka-deva 9; }} kern;"),
            format!("{first}\nlanguagesystem DFLT dflt;"),
            format!("{first}\nfeature dist useExtension {{ pos ka-deva 9; }} dist;"),
            first.replace("external.fea", "changed.fea"),
        ] {
            assert!(merge_feature_records(&mut font, &invalid).is_err());
            assert_eq!(font, original);
        }
        let text = format!("{first}\nfeature dist {{ pos ka-deva 9; }} dist;");
        merge_feature_records(&mut font, &text).unwrap();
        let added = font.features.split_off(original.features.len());
        assert_eq!(font, original);
        assert_eq!(added.len(), 2);
        assert_eq!(added[0].tag, "RBqa");
        assert_eq!(added[0].code, "pos alef-ar 7;");
        assert_eq!(added[1].tag, "dist");
        assert_eq!(added[1].code, "pos ka-deva 9;");
        assert!(!added[1].automatic && added[1].notes.is_none());
    }

    #[test]
    fn saving_a_glyphs_working_copy_publishes_edited_inline_features() {
        let scratch = crate::helper_process::TemporaryDirectory::new("glyphs-features").unwrap();
        let path = scratch.path().join("TestSans.glyphs");
        std::fs::write(&path, SOURCE).unwrap();
        let mut project = crate::font::project::Project::load(&path).unwrap();
        assert!(project.set_feature_text("feature salt { sub A by B; } salt;".into()));
        project.save().unwrap();

        let reopened = GlyphsFont::load(&path).unwrap();
        let features = &reopened.as_glyphs3().unwrap().features;
        assert_eq!(features[0].tag, "salt");
        assert_eq!(features[0].code, "sub A by B;");
    }

    #[test]
    fn saving_a_glyphs_package_edits_external_code_in_place() {
        let scratch =
            crate::helper_process::TemporaryDirectory::new("glyphspackage-features").unwrap();
        let path = scratch.path().join("TestSans.glyphspackage");
        GlyphsFont::load_str(SOURCE).unwrap().save(&path).unwrap();
        let feature_dir = path.join("features");
        std::fs::create_dir(&feature_dir).unwrap();
        std::fs::write(feature_dir.join("salt.fea"), "sub A by B;\n").unwrap();
        let languages = feature_dir.join("_Languagesystems.fea");
        std::fs::write(&languages, "languagesystem DFLT dflt;\n\n").unwrap();
        let mut project = crate::font::project::Project::load(&path).unwrap();
        let before = project
            .document_feature_text(crate::font::variable::SourceId(0))
            .unwrap();
        assert!(project.set_feature_text(before.replace("sub A by B;", "sub B by A;")));
        project.save().unwrap();
        assert_eq!(
            std::fs::read_to_string(feature_dir.join("salt.fea")).unwrap(),
            "sub B by A;\n"
        );
        assert_eq!(
            std::fs::read_to_string(languages).unwrap(),
            "languagesystem DFLT dflt;\n\n"
        );
    }

    #[test]
    fn os2_parameters_keep_inherited_values_and_preserve_unedited_encodings() {
        let source = SOURCE.replace("unitsPerEm = 1000;", r#"unitsPerEm = 1000; customParameters = ({ name = panose; value = (2,6,6,9,3,5,2,8,1,4); }, { name = isFixedPitch; value = 1; }, { name = winDescent; value = -334; }, { name = vendorID; value = TEST; }, {name = fsType; value = 4;}, {name = "Use Typo Metrics"; value = "true";});"#);
        let (mut font, mut sources) = convert_source("glyphs-os2-writeback", &source);
        assert_eq!(
            sources[0].font.font_info.open_type_os2_win_descent,
            Some(334)
        );
        let original = font.clone();
        assert!(!merge(&mut font, &sources, None).unwrap().master_metrics);
        assert_eq!(font, original);
        let info = &mut sources[0].font.font_info;
        assert_eq!(info.postscript_is_fixed_pitch, Some(true));
        assert_eq!(info.open_type_os2_panose.unwrap().proportion, 9);
        info.open_type_os2_panose.as_mut().unwrap().proportion = 3;
        info.postscript_is_fixed_pitch = Some(false);
        info.open_type_os2_vendor_id = Some("EDIT".into());
        info.open_type_os2_type = Some(vec![3, 8]);
        info.open_type_os2_selection = None;
        assert!(merge(&mut font, &sources, None).unwrap().master_metrics);
        assert_eq!(font.custom_parameters, original.custom_parameters);
        let params = &font.masters[0].custom_parameters;
        assert!(params.iter().any(|p| p.name == "panose"
            && super::super::glyphs_import::projected_panose(&p.value).unwrap()[3] == 3));
        assert!(
            params
                .iter()
                .any(|p| p.name == "vendorID" && p.value.as_str() == Some("EDIT"))
        );
        assert!(
            params
                .iter()
                .any(|p| p.name == "isFixedPitch" && p.value.as_i64() == Some(0))
        );
        assert!(params.iter().any(|p| p.name == "fsType"
            && super::super::glyphs_import::embedding_bits(&p.value) == [3, 8]));
        assert!(
            params
                .iter()
                .any(|p| p.name == "Use Typo Metrics" && p.value.as_i64() == Some(0))
        );
    }

    #[test]
    fn bracket_rule_addition_and_removal_preserve_the_base_glyph() {
        let text = SOURCE.replace(
            "fontMaster = (",
            "axes = ({name = Weight; tag = wght;}); fontMaster = (",
        );
        let (mut font, mut working) = convert_source("glyphs-bracket-structure", &text);
        let base = font.glyphs[0].clone();
        let mut ds = crate::font::persistence::memory::designspace_from_str(r#"<designspace format="4.1">
            <axes><axis name="Weight" tag="wght" minimum="100" default="100" maximum="900"/></axes>
            <rules><rule><conditionset><condition name="Weight" minimum="550"/></conditionset><sub name="A" with="A.BRACKET.1"/></rule></rules>
            <sources><source filename="TestSans-Regular.ufo"><location><dimension name="Weight" xvalue="100"/></location></source></sources></designspace>"#).unwrap();
        let mut alternate = norad::Glyph::new("A.BRACKET.1");
        alternate.width = 630.0;
        working[0].font.default_layer_mut().insert_glyph(alternate);
        let changes = merge(&mut font, &working, Some(&ds)).unwrap();
        assert!(changes.glyphs.contains("A"));
        assert_eq!(font.glyphs.len(), 2);
        assert_eq!(font.glyphs[0].layers[0], base.layers[0]);
        let brackets = bracket_alternates(&font);
        assert_eq!(brackets[0].bounds, [(Some(550.), None)]);
        assert_eq!(brackets[0].layers["m01"].width, 630.);
        ds.rules.rules.clear();
        assert!(merge(&mut font, &working, Some(&ds)).is_err());
        working[0]
            .font
            .default_layer_mut()
            .remove_glyph("A.BRACKET.1");
        merge(&mut font, &working, Some(&ds)).unwrap();
        assert_eq!(font.glyphs[0], base);
    }

    #[test]
    fn appended_axis_and_explicit_map_project_native_master_locations() {
        let (mut font, _) = convert("glyphs-new-axis");
        let ds = crate::font::persistence::memory::designspace_from_str(r#"<designspace format="4.1">
            <axes><axis name="Weight" tag="wght" minimum="100" default="400" maximum="900">
            <map input="100" output="10"/><map input="400" output="50"/><map input="900" output="100"/></axis></axes>
            <sources><source filename="TestSans-Regular.ufo"><location><dimension name="Weight" xvalue="50"/></location></source></sources></designspace>"#).unwrap();
        assert!(merge_axes(&mut font, &ds).unwrap());
        assert_eq!(font.axes[0].tag, "wght");
        assert_eq!(font.masters[0].axes_values, [50.]);
        assert_eq!(
            super::super::glyphs_import::axis_mapping(&font, 0),
            vec![(100., 10.), (400., 50.), (900., 100.)]
        );
        assert!(!merge_axes(&mut font, &ds).unwrap());
    }

    #[test]
    fn guarded_structural_package_save_reopens_compiles_and_runs_fontspector() {
        use crate::analysis::{
            fontspector,
            google_fonts::{QaProfile, Severity},
        };
        use crate::formats::foreign::ForeignDocument;
        use norad::designspace::{DesignSpaceDocument, Dimension, Instance, Source};
        let scratch = crate::helper_process::TemporaryDirectory::new("structural-glyphs").unwrap();
        let path = scratch.path().join("TestSans.glyphspackage");
        let GlyphsFont::Glyphs3(mut native) = GlyphsFont::load_str(SOURCE).unwrap() else {
            unreachable!()
        };
        native.axes.push(glyphslib::glyphs3::Axis {
            name: "Weight".into(),
            tag: "wght".into(),
            ..Default::default()
        });
        native.masters[0].axes_values = vec![400.0];
        let mut bold = native.masters[0].clone();
        bold.id = "m02".into();
        bold.name = "Bold".into();
        bold.axes_values = vec![900.0];
        native.masters.push(bold);
        for glyph in &mut native.glyphs {
            let mut layer = glyph.layers[0].clone();
            layer.layer_id = "m02".into();
            layer.width += 100.0;
            glyph.layers.push(layer);
        }
        GlyphsFont::Glyphs3(native).save(&path).unwrap();
        let info_file = path.join("fontinfo.plist");
        let raw = std::fs::read_to_string(&info_file).unwrap();
        std::fs::write(
            &info_file,
            raw.replacen('{', "{ opaqueVendorMeta = { nested = 42; };", 1),
        )
        .unwrap();
        let (foreign, mut opened, conversion) = ForeignDocument::open(&path).unwrap().unwrap();
        for file in conversion.files {
            let file_path = scratch.path().join(file.path);
            std::fs::create_dir_all(file_path.parent().unwrap()).unwrap();
            std::fs::write(&file_path, file.text).unwrap();
        }
        let ds_path = scratch.path().join("TestSans.designspace");
        let mut ds = DesignSpaceDocument::load(&ds_path).unwrap();
        let location = vec![Dimension {
            name: "Weight".into(),
            xvalue: Some(600.0),
            ..Default::default()
        }];
        ds.instances.push(Instance {
            stylename: Some("Semibold".into()),
            location: location.clone(),
            ..Default::default()
        });
        for source in &ds.sources {
            let ufo_path = scratch.path().join(&source.filename);
            let mut ufo = norad::Font::load(&ufo_path).unwrap();
            ufo.font_info.open_type_name_designer = Some("Design team".into());
            ufo.font_info.version_minor = Some(123);
            ufo.font_info.open_type_os2_typo_ascender = Some(870);
            if source.filename == "TestSans-Regular.ufo" {
                let mut intermediate = ufo.get_glyph("A").unwrap().clone();
                intermediate.width = 575.0;
                ufo.layers
                    .new_layer("Intermediate")
                    .unwrap()
                    .insert_glyph(intermediate);
            }
            ufo.save(&ufo_path).unwrap();
        }
        ds.sources.push(Source {
            filename: "TestSans-Regular.ufo".into(),
            layer: Some("Intermediate".into()),
            location,
            ..Default::default()
        });
        ds.save(&ds_path).unwrap();
        opened.save(Some(&foreign), Some(&ds_path), true).unwrap();
        let after = crate::font::project::read_glyphspackage(&path).unwrap();
        opened.save(Some(&foreign), Some(&ds_path), true).unwrap();
        assert_eq!(
            crate::font::project::read_glyphspackage(&path).unwrap(),
            after
        );
        assert!(after["fontinfo.plist"].contains("opaqueVendorMeta"));
        let native = GlyphsFont::load_package_entries(&after).unwrap();
        let native = native.as_glyphs3().unwrap();
        assert_eq!(native.version.minor, 123);
        assert_eq!(native.instances.len(), 1);
        assert_eq!(native.instances[0].name, "Semibold");
        assert_eq!(native.instances[0].axes_values, [600.]);
        assert!(
            native.glyphs[0]
                .layers
                .iter()
                .any(|layer| layer.associated_master_id.as_deref() == Some("m01")
                    && layer.width == 575.0)
        );
        let project = crate::font::project::Project::load(&path).unwrap();
        let compiled = project.compile().unwrap();
        assert_eq!(compiled.axis_tags, ["wght"]);
        let findings = fontspector::inspect(
            QaProfile::OpenType,
            vec![(
                fontspector::compiled_filename(&compiled.bytes),
                compiled.bytes.as_ref().clone(),
            )],
        )
        .unwrap();
        assert!(
            findings
                .iter()
                .any(|finding| finding.severity == Severity::Pass)
        );

        ds.sources.pop();
        ds.instances.clear();
        ds.save(&ds_path).unwrap();
        let ufo_path = scratch.path().join("TestSans-Regular.ufo");
        let mut ufo = norad::Font::load(&ufo_path).unwrap();
        ufo.layers.remove("Intermediate");
        ufo.save(&ufo_path).unwrap();
        opened.save(Some(&foreign), Some(&ds_path), true).unwrap();
        let native = GlyphsFont::load_package_entries(
            &crate::font::project::read_glyphspackage(&path).unwrap(),
        )
        .unwrap();
        assert!(native.as_glyphs3().unwrap().instances.is_empty());
        assert!(
            native.as_glyphs3().unwrap().glyphs[0]
                .layers
                .iter()
                .all(|layer| layer.associated_master_id.is_none())
        );
    }

    const SOURCE: &str = r#"{
.appVersion = "3260";
.formatVersion = 3;
familyName = "Test Sans";
fontMaster = (
{
id = m01;
name = Regular;
}
);
glyphs = (
{
glyphname = A;
layers = (
{
layerId = m01;
shapes = (
{
closed = 1;
nodes = (
(100,0,l),
(0,0,l),
(50,100,l)
);
}
);
width = 500;
}
);
unicode = 65;
},
{
glyphname = B;
layers = (
{
layerId = m01;
hints = (
{
type = Stem;
}
);
width = 400;
}
);
unicode = 66;
}
);
unitsPerEm = 1000;
}
"#;

    fn convert(tag: &str) -> (Glyphs3, Vec<WorkingSource>) {
        convert_source(tag, SOURCE)
    }

    fn convert_source(tag: &str, text: &str) -> (Glyphs3, Vec<WorkingSource>) {
        let GlyphsFont::Glyphs3(font) = GlyphsFont::load_str(text).unwrap() else {
            panic!("a Glyphs 3 source");
        };
        let files = super::super::glyphs_import::glyphs_to_ufo_files(text).unwrap();
        let scratch = crate::helper_process::TemporaryDirectory::new(tag).unwrap();
        let root = scratch.path();
        for file in &files.files {
            let path = root.join(&file.path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, &file.text).unwrap();
        }
        let sources =
            super::super::foreign::read_working_copy(&root.join("TestSans-Regular.ufo")).unwrap();
        (font, sources)
    }

    fn attributed_triangle() -> String {
        SOURCE
            .replace(
                "closed = 1;",
                "attr = { reviewPath = retained; }; closed = 1;",
            )
            .replace("(100,0,l)", "(100,0,l,{reviewNode = retained;})")
            .replace("(50,100,l)", "(50,100,l,{tip = retained;})")
    }

    #[test]
    fn native_paths_survive_moves_rotation_second_save_and_undo() {
        use crate::font::history::HistoryDirection;
        use crate::font::project::Project;
        use crate::font::variable::GlyphLayerAddress;

        for extension in ["glyphs", "glyphspackage"] {
            let scratch = crate::helper_process::TemporaryDirectory::new("native-paths").unwrap();
            let file = scratch.path().join(format!("Triangle.{extension}"));
            let source = GlyphsFont::load_str(&attributed_triangle()).unwrap();
            source.save(&file).unwrap();
            let read = || {
                let font = GlyphsFont::load(&file).unwrap();
                let Shape::Path(path) = &font.as_glyphs3().unwrap().glyphs[0].layers[0].shapes[0]
                else {
                    panic!("missing native path");
                };
                path.clone()
            };
            let mut expected = read();
            assert!(expected.attr.contains_key("reviewPath"));
            assert!(
                expected.nodes[0]
                    .user_data
                    .as_ref()
                    .unwrap()
                    .contains_key("reviewNode")
            );
            assert!(
                expected.nodes[2]
                    .user_data
                    .as_ref()
                    .unwrap()
                    .contains_key("tip")
            );

            let mut project = Project::load(&file).unwrap();
            let source = project.source_id(0).unwrap();
            let layer = project.document_source(source).unwrap().default_layer();
            let address = GlyphLayerAddress {
                glyph: "A".into(),
                layer,
            };
            let points: Vec<_> = project
                .document_layer("A", &address.layer)
                .unwrap()
                .contours()
                .next()
                .unwrap()
                .points()
                .map(|p| p.id())
                .collect();
            project
                .edit_document_layer("A", &address.layer, |draft| {
                    draft.set_point_position(points[0], kurbo::Point::new(60.0, 100.0))?;
                    Ok(())
                })
                .unwrap();
            project.save().unwrap();
            expected.nodes[2].x = 60.0;
            assert_eq!(read(), expected);

            let before = project.begin_document_layer_history(&address).unwrap();
            project
                .edit_document_layer("A", &address.layer, |draft| {
                    draft.set_contour_start(points[1])?;
                    draft.set_point_position(points[0], kurbo::Point::new(70.0, 100.0))?;
                    Ok(())
                })
                .unwrap();
            project
                .record_document_layer_history(&address, before)
                .unwrap();
            project.save().unwrap();
            expected.nodes[2].x = 70.0;
            expected.nodes.rotate_left(1);
            assert_eq!(read(), expected);

            let before = project.begin_document_layer_history(&address).unwrap();
            project
                .edit_document_layer("A", &address.layer, |draft| {
                    draft.set_point_position(points[1], kurbo::Point::new(110.0, 0.0))?;
                    Ok(())
                })
                .unwrap();
            project
                .record_document_layer_history(&address, before)
                .unwrap();
            project.save().unwrap();
            expected.nodes[2].x = 110.0;
            assert_eq!(read(), expected);

            project
                .replay_document_layer_history(&address, HistoryDirection::Undo)
                .unwrap();
            project
                .replay_document_layer_history(&address, HistoryDirection::Undo)
                .unwrap();
            project.save().unwrap();
            expected.nodes[2].x = 100.0;
            expected.nodes.rotate_right(1);
            expected.nodes[2].x = 60.0;
            assert_eq!(read(), expected);
        }
    }

    #[test]
    fn unsafe_deletion_saves_the_working_copy_and_leaves_the_original_intact() {
        let scratch = crate::helper_process::TemporaryDirectory::new("native-deletion").unwrap();
        let file = scratch.path().join("Triangle.glyphs");
        let original = attributed_triangle();
        std::fs::write(&file, &original).unwrap();
        let mut project = crate::font::project::Project::load(&file).unwrap();
        let source = project.source_id(0).unwrap();
        let layer = project.document_source(source).unwrap().default_layer();
        project
            .edit_document_layer("A", &layer, |draft| {
                let id = draft
                    .view()
                    .contours()
                    .next()
                    .unwrap()
                    .points()
                    .nth(1)
                    .unwrap()
                    .id();
                draft.delete_points(&[id])?;
                Ok(())
            })
            .unwrap();
        let error = project.save().unwrap_err().to_string();
        for part in [
            "working copy saved",
            "glyph A",
            "layer m01",
            "node userData",
            "path 0",
        ] {
            assert!(error.contains(part), "{error}");
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
        let working = norad::Font::load(project.document_source_path(source).unwrap()).unwrap();
        assert_eq!(working.get_glyph("A").unwrap().contours[0].points.len(), 2);
    }

    #[test]
    fn ambiguous_path_split_and_hinted_start_change_refuse_writeback() {
        let (mut font, mut sources) = convert_source("split", &attributed_triangle());
        let glyph = sources[0].font.get_glyph_mut("A").unwrap();
        let split = glyph.contours[0].points.split_off(2);
        glyph.contours.push(norad::Contour::new(split, None));
        let error = merge(&mut font, &sources, None).err().unwrap();
        assert!(
            error.contains("glyph A, layer m01") && error.contains("node userData"),
            "{error}"
        );

        let text = SOURCE.replace("shapes = (", "hints = ({ type = Stem; }); shapes = (");
        let (mut font, mut sources) = convert_source("hint-order", &text);
        let glyph = sources[0].font.get_glyph_mut("A").unwrap();
        glyph.contours[0].points.rotate_left(1);
        let error = merge(&mut font, &sources, None).err().unwrap();
        assert!(
            error.contains("glyph A, layer m01") && error.contains("hints"),
            "{error}"
        );
    }

    #[test]
    fn changed_master_metric_preserves_overshoot_and_unedited_defaults() {
        let text = SOURCE
            .replace(
                "fontMaster = (",
                "metrics = ({ type = ascender; });\nfontMaster = (",
            )
            .replace(
                "id = m01;",
                "id = m01; metricValues = ({ pos = 820; over = 12; });",
            );
        let (mut font, mut sources) = convert_source("master-metric", &text);
        sources[0].font.font_info.ascender = Some(850.0);
        let changes = merge(&mut font, &sources, None).unwrap();
        assert!(changes.master_metrics);
        assert_eq!(font.metrics.len(), 1);
        assert_eq!(font.masters[0].metric_values[0].pos, 850.0);
        assert_eq!(font.masters[0].metric_values[0].over, 12.0);
    }

    #[test]
    fn an_unedited_working_copy_changes_nothing() {
        let (mut font, sources) = convert("same");
        let original = font.clone();
        let changes = merge(&mut font, &sources, None).unwrap();
        assert_eq!(font, original);
        assert!(changes.glyphs.is_empty() && !changes.glyph_set && !changes.kerning);
    }

    #[test]
    fn reserved_native_backup_names_survive_unrelated_working_copy_edits() {
        let text = SOURCE.replace("layerId = m01;\nshapes = (", "associatedMasterId = m01; layerId = stash; name = \"com.runebender.proposal.saved\"; width = 638; }, { layerId = m01;\nshapes = (");
        let (mut font, mut sources) = convert_source("reserved-backup", &text);
        let mut expected = font.clone();
        expected.glyphs[0].layers[1].width = 525.;
        sources[0]
            .font
            .default_layer_mut()
            .get_glyph_mut("A")
            .unwrap()
            .width = 525.;
        merge(&mut font, &sources, None).unwrap();
        assert_eq!(font, expected);
    }

    #[test]
    fn legacy_package_combines_native_geometry_kerning_and_feature_edits() {
        let scratch = crate::helper_process::TemporaryDirectory::new("legacy-combined").unwrap();
        let stage = scratch.path().join("Test.glyphspackage");
        std::fs::create_dir_all(stage.join("glyphs")).unwrap();
        std::fs::write(stage.join("fontinfo.plist"), "{familyName = Test; unitsPerEm = 1000; fontMaster = ({id = m01; weightValue = 100;});}").unwrap();
        std::fs::write(stage.join("order.plist"), "(a)").unwrap();
        let path = stage.join("glyphs/a.glyph");
        std::fs::write(
            &path,
            r#"{
glyphname = a;
layers = ({
layerId = m01;
width = 500;
anchors = ({name = top; position = "{100, 200}"; opaque = keep;});
components = ({name = b;});
paths = ({closed = 1; nodes = ("0 0 LINE", "20 10 LINE", "0 20 LINE");});
});
}"#,
        )
        .unwrap();
        let source = GlyphsFont::load(&stage).unwrap();
        let GlyphsFont::Glyphs3(mut edited) = upgrade_source(source.clone()) else {
            unreachable!()
        };
        let GlyphsFont::Glyphs2(legacy) = source else {
            unreachable!()
        };
        let layer = &mut edited.glyphs[0].layers[0];
        layer.anchors[0].pos = (105., 203.);
        let Shape::Component(component) = &mut layer.shapes[0] else {
            unreachable!()
        };
        component.position = (2., 0.);
        let Shape::Path(contour) = &mut layer.shapes[1] else {
            unreachable!()
        };
        contour.nodes[0].x = 3.;
        edited
            .kerning
            .entry("m01".into())
            .or_default()
            .entry("a".into())
            .or_default()
            .insert("a".into(), -11.);
        edited.features.push(glyphslib::common::Feature {
            tag: "RBqa".into(),
            code: "pos a 7;".into(),
            ..Default::default()
        });
        let changes = Changes {
            glyphs: HashSet::from(["a".into()]),
            features: true,
            kerning: true,
            ..Default::default()
        };
        patch_legacy_package(&stage, legacy, &edited, &changes).unwrap();
        verify_legacy_package(&stage, &edited).unwrap();
        let info = std::fs::read_to_string(stage.join("fontinfo.plist")).unwrap();
        let info = Plist::parse(&info).unwrap();
        let features = info.get("features").unwrap().as_array().unwrap();
        assert_eq!(
            features[0].get("name").and_then(Plist::as_str),
            Some("RBqa")
        );
        let text = std::fs::read_to_string(path).unwrap();
        assert!(text.contains("opaque") && text.contains("keep"));
        assert!(!text.contains("shapes"));
    }

    #[test]
    fn legacy_package_rejects_changes_hidden_by_older_fields() {
        let scratch = crate::helper_process::TemporaryDirectory::new("legacy-stage").unwrap();
        let stage = scratch.path().join("Test.glyphspackage");
        std::fs::create_dir_all(stage.join("glyphs")).unwrap();
        std::fs::write(stage.join("fontinfo.plist"), "{familyName = Test; unitsPerEm = 1000; fontMaster = ({id = m01; weightValue = 100;});}").unwrap();
        std::fs::write(stage.join("order.plist"), "(a)").unwrap();
        std::fs::write(stage.join("glyphs/a.glyph"), r#"{glyphname = a; layers = ({layerId = m01; width = 500; anchors = ({name = top; position = "{100, 200}"; pos = (105,203);});});}"#).unwrap();
        let GlyphsFont::Glyphs3(mut expected) = upgrade_source(GlyphsFont::load(&stage).unwrap())
        else {
            panic!("expected upgraded source")
        };
        verify_legacy_package(&stage, &expected).unwrap();
        let anchor = &mut expected.glyphs[0].layers[0].anchors[0];
        anchor.pos = (105., 203.);
        assert!(verify_legacy_package(&stage, &expected).is_err());
    }

    #[test]
    fn legacy_spacing_preserves_original_instances_and_opaque_fields() {
        let scratch = crate::helper_process::TemporaryDirectory::new("legacy").unwrap();
        let path = scratch.path().join("Source.glyphs");
        let stage = scratch.path().join("New.glyphs");
        let text = r#"{familyName = Test; unitsPerEm = 1000; opaque = retained;
fontMaster = ({id = m01; weightValue = 100;});
instances = ({name = Regular; weightClass = Regular;});
glyphs = ({glyphname = A; unicode = 0041; layers = ({layerId = m01; width = 500;});});}"#;
        std::fs::write(&path, text).unwrap();
        let GlyphsFont::Glyphs3(mut before) = upgrade_source(GlyphsFont::load_str(text).unwrap())
        else {
            panic!("expected upgraded source")
        };
        let mut edited = before.clone();
        edited.glyphs[0].layers[0].width = 525.;
        assert!(write_legacy_widths(&path, &stage, &mut before, &edited).unwrap());
        let written = std::fs::read_to_string(&stage).unwrap();
        assert_eq!(
            written,
            text.replace("width = 500;", "width = 525;"),
            "legacy single-file width save must change only the edited width"
        );
        let actual = Plist::parse(&written).unwrap();
        let expected = Plist::parse(&text.replace("width = 500;", "width = 525;")).unwrap();
        assert!(same_native_value(&actual, &expected));
    }

    #[test]
    fn legacy_single_file_combines_geometry_anchor_component_kerning_and_feature_edits() {
        let scratch = crate::helper_process::TemporaryDirectory::new("legacy-single").unwrap();
        let path = scratch.path().join("Source.glyphs");
        let stage = scratch.path().join("Edited.glyphs");
        let text = r#"{
familyName = Test;
opaqueTop = kept;
unitsPerEm = 1000;
fontMaster = (
{
id = m01;
weightValue = 100;
}
);
glyphs = (
{
glyphname = a;
layers = (
{
anchors = (
{
name = top;
opaque = keep;
position = "{100, 200}";
}
);
components = (
{
name = b;
}
);
layerId = m01;
paths = (
{
closed = 1;
nodes = (
"0 0 LINE",
"20 10 LINE",
"0 20 LINE"
);
}
);
width = 500;
}
);
},
{
glyphname = b;
userData = { note = verbatim; };
layers = (
{
layerId = m01;
width =   400;
}
);
}
);
}
"#;
        std::fs::write(&path, text).unwrap();
        let source = GlyphsFont::load(&path).unwrap();
        let GlyphsFont::Glyphs3(mut edited) = upgrade_source(source.clone()) else {
            unreachable!()
        };
        let GlyphsFont::Glyphs2(legacy) = source else {
            unreachable!()
        };
        let layer = &mut edited.glyphs[0].layers[0];
        layer.anchors[0].pos = (105., 203.);
        let Shape::Component(component) = &mut layer.shapes[0] else {
            unreachable!()
        };
        component.position = (2., 0.);
        let Shape::Path(contour) = &mut layer.shapes[1] else {
            unreachable!()
        };
        contour.nodes[0].x = 3.;
        edited
            .kerning
            .entry("m01".into())
            .or_default()
            .entry("a".into())
            .or_default()
            .insert("a".into(), -11.);
        edited.features.push(glyphslib::common::Feature {
            tag: "RBqa".into(),
            code: "pos a 7;".into(),
            ..Default::default()
        });
        let changes = Changes {
            glyphs: HashSet::from(["a".into()]),
            features: true,
            kerning: true,
            ..Default::default()
        };
        assert!(
            patch_legacy_single_file(&path, &stage, legacy, &edited, &changes).unwrap(),
            "single-file Glyphs 2 edit must patch in place without upgrading to Glyphs 3"
        );
        let written = std::fs::read_to_string(&stage).unwrap();
        assert!(!written.contains(".formatVersion = 3"));
        assert!(!written.contains("shapes ="));
        assert!(written.contains("opaqueTop = kept;"));
        assert!(written.contains("opaque = keep;"));
        assert!(written.contains("userData = { note = verbatim; };"));
        assert!(written.contains("width =   400;"));
        assert!(written.contains("\"3 0 LINE\""));
        assert!(written.contains("position = \"{105, 203}\";"));
        assert!(written.contains("name = RBqa;"));
    }

    #[test]
    fn glyphs3_single_file_width_edit_changes_only_one_line() {
        let scratch = crate::helper_process::TemporaryDirectory::new("g3-minimal-diff").unwrap();
        let path = scratch.path().join("Source.glyphs");
        let stage = scratch.path().join("Edited.glyphs");
        let text = r#"{
.formatVersion = 3;
familyName = TestSans;
axes = (
{
name = Weight;
tag = wght;
}
);
customParameters = (
{
name = fsType;
value = (
);
}
);
fontMaster = (
{
axesValues = (
400
);
id = m01;
name = Regular;
}
);
glyphs = (
{
glyphname = A;
layers = (
{
layerId = m01;
shapes = (
{
closed = 1;
nodes = (
(0,0,l),
(100,0,l),
(50,100,l)
);
}
);
width = 500;
}
);
unicode = 65;
},
{
glyphname = B;
layers = (
{
layerId = m01;
width = 400;
}
);
unicode = 66;
}
);
unitsPerEm = 1000;
}
"#;
        std::fs::write(&path, text).unwrap();
        let (_, mut sources) = convert_source("g3-minimal", text);
        sources[0]
            .font
            .default_layer_mut()
            .get_glyph_mut("A")
            .unwrap()
            .width = 777.;
        write_back(&path, &sources, &stage).unwrap();
        let written = std::fs::read_to_string(&stage).unwrap();
        assert_eq!(
            written,
            text.replace("width = 500;", "width = 777;"),
            "Glyphs 3 single-file width edit must change only that single line"
        );
    }

    #[test]
    fn spacing_write_preserves_native_numbers_and_unmodeled_fields() {
        let scratch = crate::helper_process::TemporaryDirectory::new("precision").unwrap();
        let path = scratch.path().join("Source.glyphs");
        let stage = scratch.path().join("New.glyphs");
        let text = SOURCE
            .replace("width = 400;", "width = 659.96078;")
            .replace("width = 500;", "exactNumber = 1.23456789; width = 500;")
            .replace(
                "unitsPerEm = 1000;",
                "opaque = retained; unitsPerEm = 1000;",
            );
        std::fs::write(&path, &text).unwrap();
        let (_, mut sources) = convert_source("precise-width", &text);
        sources[0]
            .font
            .default_layer_mut()
            .get_glyph_mut("A")
            .unwrap()
            .width = 525.;
        write_back(&path, &sources, &stage).unwrap();
        let actual = Plist::parse(&std::fs::read_to_string(&stage).unwrap()).unwrap();
        let expected = Plist::parse(&text.replace("width = 500;", "width = 525;")).unwrap();
        assert!(same_native_value(&actual, &expected));
    }

    #[test]
    fn staged_axis_validation_rejects_extra_master_and_instance_coordinates() {
        let scratch = crate::helper_process::TemporaryDirectory::new("axis-count").unwrap();
        let stage = scratch.path().join("New.glyphs");
        let text = SOURCE
            .replace("fontMaster = (", "axes = ({name = Weight; tag = wght;}, {name = Width; tag = wdth;}); fontMaster = (")
            .replace("id = m01;", "id = m01; axesValues = (95,100);")
            .replace("glyphs = (", "instances = ({name = Regular; axesValues = (110,100);}); glyphs = (");
        std::fs::write(&stage, &text).unwrap();
        validate_staged_axes(&stage).unwrap();
        for (values, field) in [("95,100", "master m01"), ("110,100", "instance Regular")] {
            std::fs::write(&stage, text.replace(values, &format!("{values},0"))).unwrap();
            let error = validate_staged_axes(&stage).unwrap_err();
            assert!(error.contains(field), "{error}");
        }
    }

    #[test]
    fn spacing_and_anchor_edits_preserve_glyphs_shape_and_anchor_records() {
        let text = SOURCE
            .replace(
                "layerId = m01;\nshapes = (",
                "layerId = m01;\nanchors = ({ name = top; pos = (50,100); locked = 1; userData = { note = kept; }; });\nshapes = ({ ref = B; locked = 1; },",
            )
            .replace("(100,0,l)", "(100,0,l,{ note = kept; })");
        let (mut font, mut sources) = convert_source("spacing-and-anchors", &text);
        let mut expected = font.clone();
        expected.glyphs[0].layers[0].width = 525.0;
        sources[0]
            .font
            .default_layer_mut()
            .get_glyph_mut("A")
            .unwrap()
            .width = 525.0;
        merge(&mut font, &sources, None).unwrap();
        assert_eq!(font, expected, "a width edit changes only the width");

        sources[0]
            .font
            .default_layer_mut()
            .get_glyph_mut("A")
            .unwrap()
            .anchors[0]
            .x = 60.0;
        expected.glyphs[0].layers[0].anchors[0].pos.0 = 60.0;
        merge(&mut font, &sources, None).unwrap();
        assert_eq!(font, expected, "moving top retains its lock and user data");
    }

    #[test]
    fn backup_layers_open_as_ufo_layers_and_save_back_edited_added_and_deleted() {
        let text = SOURCE.replace(
            "layerId = m01;\nshapes = (",
            r#"associatedMasterId = m01;
layerId = "AAAA-1";
name = "Nov 15, 26 at 16:00";
shapes = (
{
closed = 1;
nodes = (
(200,0,l),
(0,0,l),
(100,200,l)
);
}
);
width = 620;
},
{
associatedMasterId = m01;
attr = { coordinates = (500); };
layerId = "BBBB-2";
name = "{500}";
width = 510;
},
{
layerId = m01;
shapes = ("#,
        );
        let (mut font, mut sources) = convert_source("backup", &text);
        let before = font.clone();

        // The backup layer is a UFO layer of the same name; the brace layer is not read.
        let ufo = &mut sources[0].font;
        let backup = ufo
            .layers
            .get("Nov 15, 26 at 16:00")
            .expect("the backup layer opens");
        assert_eq!(backup.get_glyph("A").unwrap().width, 620.0);
        assert!(ufo.layers.get("{500}").is_none());
        assert_eq!(ufo.default_layer().get_glyph("A").unwrap().width, 500.0);
        let changes = merge(&mut font, &sources, None).unwrap();
        assert_eq!(font, before, "an unedited backup layer changes nothing");
        assert!(changes.glyphs.is_empty());

        // Edit the backup layer, and add a second one, as the Layers panel does.
        let ufo = &mut sources[0].font;
        let mut edited = ufo
            .layers
            .get("Nov 15, 26 at 16:00")
            .unwrap()
            .get_glyph("A")
            .unwrap()
            .clone();
        edited.width = 640.0;
        ufo.layers
            .get_mut("Nov 15, 26 at 16:00")
            .unwrap()
            .insert_glyph(edited.clone());
        edited.width = 700.0;
        ufo.layers
            .new_layer("Wide sketch")
            .unwrap()
            .insert_glyph(edited);
        merge(&mut font, &sources, None).unwrap();
        let glyph = font.glyphs.iter().find(|glyph| glyph.name == "A").unwrap();
        let layer = |name: &str| {
            glyph
                .layers
                .iter()
                .find(|layer| layer.name.as_deref() == Some(name))
        };
        let backup = layer("Nov 15, 26 at 16:00").unwrap();
        assert_eq!(backup.width, 640.0);
        assert_eq!(
            backup.layer_id, "AAAA-1",
            "an edited layer keeps its identity"
        );
        let added = layer("Wide sketch").expect("a new UFO layer is added");
        assert_eq!(added.width, 700.0);
        assert_eq!(added.associated_master_id.as_deref(), Some("m01"));
        assert_ne!(added.layer_id, "m01");
        assert!(layer("{500}").is_some(), "the brace layer is left alone");
        let master = glyph
            .layers
            .iter()
            .find(|layer| layer.layer_id == "m01")
            .unwrap();
        assert_eq!(master.width, 500.0);

        // Deleting the UFO layer deletes the backup layer, and only that.
        sources[0].font.layers.remove("Nov 15, 26 at 16:00");
        merge(&mut font, &sources, None).unwrap();
        let glyph = font.glyphs.iter().find(|glyph| glyph.name == "A").unwrap();
        let names: Vec<_> = glyph
            .layers
            .iter()
            .filter_map(|l| l.name.as_deref())
            .collect();
        assert!(!names.contains(&"Nov 15, 26 at 16:00"), "{names:?}");
        assert!(
            names.contains(&"Wide sketch") && names.contains(&"{500}"),
            "{names:?}"
        );
    }

    #[test]
    fn duplicate_backup_names_keep_their_own_identity_on_repeated_saves() {
        let text = SOURCE.replace(
            "layerId = m01;\nshapes = (",
            r#"associatedMasterId = m01; layerId = first; name = "Snapshot"; width = 620;
}, {
associatedMasterId = m01; layerId = second; name = "Snapshot"; width = 630;
}, {
associatedMasterId = m01; layerId = existing; name = "Snapshot (2)"; width = 640;
}, {
layerId = m01;
shapes = ("#,
        );
        let (mut font, mut sources) = convert_source("duplicate-backups", &text);
        let original = font.clone();
        merge(&mut font, &sources, None).unwrap();
        assert_eq!(
            font, original,
            "import aliases leave the source names intact"
        );

        let layers = &mut sources[0].font.layers;
        assert_eq!(
            layers
                .get("Snapshot (2)")
                .unwrap()
                .get_glyph("A")
                .unwrap()
                .width,
            640.
        );
        let second = layers
            .get_mut("Snapshot (3)")
            .unwrap()
            .get_glyph_mut("A")
            .unwrap();
        assert_eq!(second.width, 630.);
        second.width = 650.;
        let first = layers.remove("Snapshot").unwrap();

        let mut expected = original.clone();
        expected.glyphs[0]
            .layers
            .retain(|layer| layer.layer_id != "first");
        expected.glyphs[0].layers[0].width = 650.;
        for _ in 0..2 {
            merge(&mut font, &sources, None).unwrap();
            assert_eq!(font, expected, "only the edited and deleted layers change");
        }

        // Undoing a deletion also keeps the native name and ID.
        sources[0]
            .font
            .layers
            .new_layer("Snapshot")
            .unwrap()
            .insert_glyph(first.get_glyph("A").unwrap().clone());
        merge(&mut font, &sources, None).unwrap();
        let restored = font.glyphs[0]
            .layers
            .iter()
            .find(|layer| layer.layer_id == "first")
            .unwrap();
        assert_eq!(restored.name.as_deref(), Some("Snapshot"));
        assert_eq!(restored.width, 620.);
    }

    #[test]
    fn skipped_glyphs_survive_but_deliberate_deletions_do_not() {
        let text = SOURCE.replace(
            "glyphs = (",
            r#"glyphs = (
{
glyphname = Alternate;
layers = ({ layerId = alternate; associatedMasterId = m01; width = 321;
hints = ({ type = Stem; }); });
},
{
glyphname = Broken;
layers = ({ layerId = m01; width = 123; shapes = ({ ref = Missing; }); });
},
{
glyphname = Composite;
layers = ({ layerId = m01; width = 400; shapes = ({ ref = B; }); });
},"#,
        );
        let (mut font, mut sources) = convert_source("skipped", &text);
        assert!(sources[0].font.get_glyph("Alternate").is_none());
        assert!(sources[0].font.get_glyph("Broken").is_none());
        assert!(sources[0].font.get_glyph("Composite").is_some());
        let before = font.clone();
        let changes = merge(&mut font, &sources, None).unwrap();
        assert_eq!(font, before);
        assert!(!changes.glyph_set);

        let layer = sources[0].font.default_layer_mut();
        layer.remove_glyph("B");
        layer.insert_glyph(norad::Glyph::new("New"));
        merge(&mut font, &sources, None).unwrap();
        assert!(!font.glyphs.iter().any(|glyph| glyph.name == "B"));
        assert!(font.glyphs.iter().any(|glyph| glyph.name == "New"));

        // Deleting the base on the previous save made Composite unimportable now,
        // but the original imported inventory still identifies its deletion.
        let layer = sources[0].font.default_layer_mut();
        layer.remove_glyph("Composite");
        layer.remove_glyph("New");
        merge(&mut font, &sources, None).unwrap();
        let names: Vec<_> = font
            .glyphs
            .iter()
            .map(|glyph| glyph.name.as_str())
            .collect();
        assert_eq!(names, ["Alternate", "Broken", "A"]);
        for name in ["Alternate", "Broken"] {
            assert_eq!(
                font.glyphs.iter().find(|glyph| glyph.name == name),
                before.glyphs.iter().find(|glyph| glyph.name == name)
            );
        }
    }

    #[test]
    fn package_glyph_names_are_read_back() {
        assert_eq!(glyph_name_in("{\nglyphname = A;\n"), Some("A".into()));
        assert_eq!(
            glyph_name_in("{\nglyphname = \".notdef\";\n"),
            Some(".notdef".into())
        );
    }

    #[test]
    fn edits_replace_only_their_layers() {
        let (mut font, mut sources) = convert("edit");
        let layer = sources[0].font.default_layer_mut();
        layer.get_glyph_mut("A").unwrap().width = 520.0;
        let mut c = norad::Glyph::new("C");
        c.width = 300.0;
        c.codepoints = ['C'].into_iter().collect();
        c.components.push(norad::Component::new(
            norad::Name::new("A").unwrap(),
            norad::AffineTransform {
                x_scale: -1.0,
                xy_scale: 0.0,
                yx_scale: 0.0,
                y_scale: 1.0,
                x_offset: 500.0,
                y_offset: 0.0,
            },
            None,
        ));
        layer.insert_glyph(c);
        layer.remove_glyph("B");
        merge(&mut font, &sources, None).unwrap();

        let names: Vec<_> = font
            .glyphs
            .iter()
            .map(|glyph| glyph.name.as_str())
            .collect();
        assert_eq!(names, ["A", "C"]);
        let a = &font.glyphs[0].layers[0];
        assert_eq!(a.width, 520.0);
        let Shape::Path(path) = &a.shapes[0] else {
            panic!("a path")
        };
        assert_eq!((path.nodes[2].x, path.nodes[2].y), (50.0, 100.0));
        let c = &font.glyphs[1];
        assert_eq!(c.unicode, [67]);
        assert!(c.export);
        let Shape::Component(component) = &c.layers[0].shapes[0] else {
            panic!("a component")
        };
        assert_eq!(
            (component.scale, component.position),
            ((-1.0, 1.0), (500.0, 0.0))
        );
        assert_eq!(c.layers[0].layer_id, "m01");
    }

    /// Glyphs 3 right-to-left kerning: reh is the first glyph of the pair and kerns with its
    /// left side, so its left group is its first-side group.
    const RTL_SOURCE: &str = r#"{
.appVersion = "3260";
.formatVersion = 3;
familyName = "Test Sans";
fontMaster = (
{
id = m01;
name = Regular;
}
);
glyphs = (
{
glyphname = "reh-ar";
kernLeft = reh;
layers = (
{
layerId = m01;
width = 400;
}
);
unicode = 1585;
},
{
glyphname = "alef-ar";
kernRight = alef;
layers = (
{
layerId = m01;
width = 200;
}
);
unicode = 1575;
},
{
glyphname = A;
kernLeft = A;
kernRight = A;
layers = (
{
layerId = m01;
width = 500;
}
);
unicode = 65;
}
);
kerningLTR = {
m01 = {
"@MMK_L_A" = {
"@MMK_R_A" = -20;
};
};
};
kerningRTL = {
m01 = {
"@MMK_R_reh" = {
"@MMK_L_alef" = -60;
};
};
};
unitsPerEm = 1000;
}"#;

    /// The UFO kerning of a converted source, as (first, second, value).
    fn ufo_pairs(text: &str) -> Vec<(String, String, f64)> {
        let files = super::super::glyphs_import::glyphs_to_ufo_files(text).unwrap();
        let kerning = files
            .files
            .iter()
            .find(|file| file.path == "TestSans-Regular.ufo/kerning.plist")
            .expect("a kerning plist");
        let value: plist::Dictionary = plist::from_bytes(kerning.text.as_bytes()).unwrap();
        let mut pairs = Vec::new();
        for (first, row) in value {
            for (second, value) in row.into_dictionary().unwrap() {
                pairs.push((first.clone(), second, value.as_real().unwrap()));
            }
        }
        pairs.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        pairs
    }

    #[test]
    fn right_to_left_kerning_imports_and_writes_back() {
        // The import merges both tables, with the groups of a right-to-left glyph swapped.
        assert_eq!(
            ufo_pairs(RTL_SOURCE),
            [
                ("public.kern1.A".into(), "public.kern2.A".into(), -20.0),
                ("public.kern1.reh".into(), "public.kern2.alef".into(), -60.0),
            ]
        );
        let files = super::super::glyphs_import::glyphs_to_ufo_files(RTL_SOURCE).unwrap();
        let groups = files
            .files
            .iter()
            .find(|file| file.path == "TestSans-Regular.ufo/groups.plist")
            .unwrap();
        let groups: plist::Dictionary = plist::from_bytes(groups.text.as_bytes()).unwrap();
        let members = |group: &str| -> Vec<String> {
            groups
                .get(group)
                .and_then(|value| value.as_array())
                .map(|members| {
                    members
                        .iter()
                        .filter_map(|member| member.as_string().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        assert_eq!(members("public.kern1.reh"), ["reh-ar"]);
        assert_eq!(members("public.kern2.alef"), ["alef-ar"]);
        assert_eq!(members("public.kern2.reh"), Vec::<String>::new());

        // An unedited working copy changes nothing.
        let (mut font, sources) = convert_source("rtl-same", RTL_SOURCE);
        let original = font.clone();
        let changes = merge(&mut font, &sources, None).unwrap();
        assert_eq!(font, original);
        assert!(!changes.kerning);

        // An edited value stays right to left, a new pair of right-to-left glyphs goes to
        // `kerningRTL`, and a new Latin pair to `kerningLTR`.
        let (mut font, mut sources) = convert_source("rtl-edit", RTL_SOURCE);
        let name = |text: &str| norad::Name::new(text).unwrap();
        let kerning = &mut sources[0].font.kerning;
        kerning
            .get_mut(&name("public.kern1.reh"))
            .unwrap()
            .insert(name("public.kern2.alef"), -80.0);
        kerning
            .entry(name("reh-ar"))
            .or_default()
            .insert(name("alef-ar"), -10.0);
        kerning
            .entry(name("A"))
            .or_default()
            .insert(name("A"), -5.0);
        let changes = merge(&mut font, &sources, None).unwrap();
        assert!(changes.kerning);
        let table = |kerning: &BTreeMap<String, BTreeMap<String, BTreeMap<String, f32>>>| {
            kerning
                .get("m01")
                .into_iter()
                .flatten()
                .flat_map(|(first, row)| {
                    row.iter()
                        .map(move |(second, value)| (first.clone(), second.clone(), *value))
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            table(&font.kerning_rtl),
            [
                ("@MMK_R_reh".to_owned(), "@MMK_L_alef".to_owned(), -80.0),
                ("reh-ar".to_owned(), "alef-ar".to_owned(), -10.0),
            ]
        );
        assert_eq!(
            table(&font.kerning),
            [
                ("@MMK_L_A".to_owned(), "@MMK_R_A".to_owned(), -20.0),
                ("A".to_owned(), "A".to_owned(), -5.0),
            ]
        );
        // The groups of the right-to-left glyph keep their sides.
        let reh = font
            .glyphs
            .iter()
            .find(|glyph| glyph.name == "reh-ar")
            .unwrap();
        assert_eq!(
            (reh.kern_left.as_deref(), reh.kern_right.as_deref()),
            (Some("reh"), None)
        );

        // The written file opens with the edited values.
        let scratch = crate::helper_process::TemporaryDirectory::new("rb-glyphs-rtl").unwrap();
        let path = scratch.path().join("font.glyphs");
        GlyphsFont::Glyphs3(font).save(&path).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            ufo_pairs(&written),
            [
                ("A".into(), "A".into(), -5.0),
                ("public.kern1.A".into(), "public.kern2.A".into(), -20.0),
                ("public.kern1.reh".into(), "public.kern2.alef".into(), -80.0),
                ("reh-ar".into(), "alef-ar".into(), -10.0),
            ]
        );
    }

    #[test]
    fn master_background_layers_open_round_trip_add_edit_and_clear() {
        let source = r#"{
.formatVersion = 3;
familyName = BgDemo;
fontMaster = (
{
id = m0;
name = Regular;
}
);
glyphs = (
{
glyphname = A;
layers = (
{
background = {
anchors = ({ name = top; pos = (250,700); });
shapes = ({ closed = 1; nodes = ((10,20,l),(110,20,l),(110,220,l),(10,220,l)); });
};
layerId = m0;
shapes = ({ closed = 1; nodes = ((0,0,l),(100,0,l),(100,200,l),(0,200,l)); });
width = 600;
}
);
unicode = 65;
},
{
glyphname = B;
layers = (
{
layerId = m0;
shapes = ({ closed = 1; nodes = ((5,5,l),(85,5,l),(85,185,l),(5,185,l)); });
width = 580;
}
);
unicode = 66;
},
{
glyphname = C;
layers = (
{
background = {};
layerId = m0;
width = 500;
}
);
unicode = 67;
}
);
unitsPerEm = 1000;
}"#;
        let scratch = crate::helper_process::TemporaryDirectory::new("rb-glyphs-bg").unwrap();
        let path = scratch.path().join("BgDemo.glyphs");
        std::fs::write(&path, source).unwrap();

        let mut project = crate::font::project::Project::load(&path).unwrap();
        assert!(
            !project
                .import_warnings()
                .iter()
                .any(|warning| warning.contains("backgrounds")),
            "master backgrounds should not emit skipped-background warnings: {:?}",
            project.import_warnings()
        );
        let source_id = project.source_id(0).unwrap();
        let fg_layer = project.document_source(source_id).unwrap().default_layer();
        let (bg_layer, a_bg) = project
            .document_background_layer("A", source_id)
            .expect("A background imported into public.background");
        assert_eq!(bg_layer.name, "public.background");
        assert!(a_bg.codepoints().next().is_none());
        assert_eq!(a_bg.contours().count(), 1);
        assert_eq!(a_bg.anchors().count(), 1);
        assert!(project.document_background_layer("B", source_id).is_none());
        assert!(project.document_background_layer("C", source_id).is_none());

        // Add B's background from its foreground and clear A's background.
        assert!(
            project
                .copy_document_layer_to_background(&crate::font::variable::GlyphLayerAddress {
                    glyph: "B".into(),
                    layer: fg_layer.clone(),
                })
                .unwrap()
                .is_some()
        );
        assert!(
            project
                .clear_document_background("A", source_id)
                .unwrap()
                .is_some()
        );
        project.save().unwrap();

        // Verify written .glyphs file directly and via reopen.
        let saved = GlyphsFont::load(&path).unwrap();
        let GlyphsFont::Glyphs3(saved) = saved else {
            panic!("expected Glyphs 3");
        };
        let glyph_bg = |name: &str| {
            saved
                .glyphs
                .iter()
                .find(|glyph| glyph.name == name)
                .unwrap()
                .layers[0]
                .background
                .as_ref()
        };
        assert!(
            glyph_bg("A").is_none(),
            "cleared background should be removed"
        );
        let b_bg = glyph_bg("B").expect("copied background should be written back");
        assert_eq!(b_bg.shapes.len(), 1);
        assert_eq!(b_bg.width, 580.0);
        assert!(
            glyph_bg("C").is_some(),
            "untouched empty background on C should survive"
        );

        let reopened = crate::font::project::Project::load(&path).unwrap();
        let reopened_source = reopened.source_id(0).unwrap();
        assert!(
            reopened
                .document_background_layer("A", reopened_source)
                .is_none()
        );
        let (_, b_reopened) = reopened
            .document_background_layer("B", reopened_source)
            .expect("B background survives reopen");
        assert_eq!(b_reopened.contours().count(), 1);
        assert!(b_reopened.codepoints().next().is_none());
    }

    #[test]
    fn glyphs_metrics_keys_import_edit_and_round_trip() {
        let source = r#"{
.formatVersion = 3;
familyName = MetricsKeyDemo;
fontMaster = ({ id = m0; name = Regular; });
glyphs = (
{
glyphname = H;
layers = ({ layerId = m0; shapes = ({ closed = 1; nodes = ((50,0,l),(150,0,l),(150,700,l),(50,700,l)); }); width = 600; });
unicode = 72;
},
{
glyphname = I;
layers = ({ layerId = m0; metricLeft = "=H"; metricRight = "=|H"; shapes = ({ closed = 1; nodes = ((10,0,l),(110,0,l),(110,700,l),(10,700,l)); }); width = 220; });
metricWidth = "=H/2";
unicode = 73;
}
);
unitsPerEm = 1000;
}"#;
        let scratch = crate::helper_process::TemporaryDirectory::new("rb-glyphs-mkeys").unwrap();
        let path = scratch.path().join("MetricsKeyDemo.glyphs");
        std::fs::write(&path, source).unwrap();

        let mut project = crate::font::project::Project::load(&path).unwrap();
        let source_id = project.source_id(0).unwrap();
        let layer = project.document_source(source_id).unwrap().default_layer();
        let view = project.document_layer("I", &layer).unwrap();
        assert_eq!(view.metrics_key(true).unwrap(), Some("=H"));
        assert_eq!(view.metrics_key(false).unwrap(), Some("=|H"));
        assert_eq!(view.width_metrics_key().unwrap(), Some("=H/2"));

        // Edit right metrics key and clear width metrics key, leaving left metrics key untouched.
        let address = crate::font::variable::GlyphLayerAddress {
            glyph: "I".into(),
            layer: layer.clone(),
        };
        let mut tx = project.begin_document_layer_transaction(&address).unwrap();
        tx.draft_mut()
            .set_metrics_key(false, Some("=H+10".into()))
            .unwrap();
        tx.draft_mut().set_width_metrics_key(None).unwrap();
        project
            .commit_document_layer_group("edit metrics keys", vec![tx])
            .unwrap();
        project.save().unwrap();

        let saved = GlyphsFont::load(&path).unwrap();
        let GlyphsFont::Glyphs3(saved) = saved else {
            panic!("expected Glyphs 3");
        };
        let i_glyph = saved.glyphs.iter().find(|g| g.name == "I").unwrap();
        assert_eq!(i_glyph.layers[0].metric_left.as_deref(), Some("=H"));
        assert_eq!(i_glyph.layers[0].metric_right.as_deref(), Some("=H+10"));
        assert_eq!(i_glyph.layers[0].metric_width, None);
    }
}
