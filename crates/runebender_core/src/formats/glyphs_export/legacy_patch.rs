// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Glyphs 2 span-preserving single-file and package write-back helpers.

use std::collections::HashMap;
use std::path::Path;

use glyphslib::glyphs3::{Glyphs3, Shape};
use glyphslib::{Font as GlyphsFont, Plist};

use crate::formats::glyphs_import::upgrade_source;

use super::features::external_feature_record;
use super::native_preserve::{
    Changes, glyph_name_in, patch_native_record, same_native_value, take_glyphs,
    write_native_record_preserving,
};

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
pub(super) fn patch_legacy_single_file(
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
pub(super) fn patch_legacy_package(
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
pub(super) fn verify_legacy_package(stage: &Path, expected: &Glyphs3) -> Result<(), String> {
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
pub(super) fn write_legacy_widths(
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
pub(super) fn validate_staged_axes(stage: &Path) -> Result<(), String> {
    let staged = if stage.is_dir() {
        GlyphsFont::load(stage)
    } else {
        crate::formats::glyphs_codec::parse(
            &std::fs::read_to_string(stage).map_err(|e| e.to_string())?,
        )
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
        if crate::formats::glyphs_import::projected_instance(instance)
            || !instance.axes_values.is_empty()
        {
            check("instance", &instance.name, &instance.axes_values)?;
        }
    }
    Ok(())
}
