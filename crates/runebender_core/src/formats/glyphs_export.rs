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

use crate::font::model::corner_components::{
    CORNER_COMPONENTS_KEY, CornerAlignment, CornerComponent, CornerComponentKind,
};
use crate::font::model::smart_components::{SMART_COMPONENT_VALUES_KEY, SmartComponentValues};

use super::foreign::{WorkingSource, same_anchors, same_shapes};
use super::glyphs_import::{
    BracketAlternate, PROJECTED_LAYER_PREFIX, background_layer_to_norad, bracket_alternates,
    glyph_metadata, has_background_content, is_backup_layer, kern_name, layer_to_norad,
    master_ufo_name, projected_layer, rtl_kern_name, rtl_kerning_glyphs, ufo_kerning,
    upgrade_source,
};

mod features;
mod legacy_patch;
mod native_preserve;
#[cfg(test)]
mod tests;

use features::{
    edit_external_feature_records, edited_feature_text, external_feature_record,
    merge_feature_records,
};
use legacy_patch::{
    patch_legacy_package, patch_legacy_single_file, validate_staged_axes, verify_legacy_package,
    write_legacy_widths,
};
use native_preserve::{
    Changes, end_with_newlines, preserve_package_records, restore_unchanged_package_files,
    save_single_file,
};
#[cfg(test)]
use native_preserve::{glyph_name_in, same_native_value};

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
            && imported.lib.get(CORNER_COMPONENTS_KEY) == edited.lib.get(CORNER_COMPONENTS_KEY)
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
                && imported.lib.get(CORNER_COMPONENTS_KEY) == edited.lib.get(CORNER_COMPONENTS_KEY)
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
    let hinted = layer.hints.iter().any(|hint| !is_corner_or_cap_hint(hint));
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
    let edited_corners = CornerComponent::from_lib(&glyph.lib);
    let imported_corners = imported
        .map(|old| CornerComponent::from_lib(&old.lib))
        .unwrap_or_default();
    let corners_changed = imported_corners != edited_corners;
    let contour_indexing_changed =
        imported.is_none_or(|old| {
            old.contours.len() != glyph.contours.len()
                || old.contours.iter().zip(&glyph.contours).any(|(a, b)| {
                    a.points.len() != b.points.len() || a.is_closed() != b.is_closed()
                })
        });
    let shapes_unchanged = imported.is_some_and(|old| {
        same_shapes(old, glyph)
            && old.lib.get(SMART_COMPONENT_VALUES_KEY) == glyph.lib.get(SMART_COMPONENT_VALUES_KEY)
            && old
                .contours
                .iter()
                .zip(&glyph.contours)
                .all(|(before, after)| before.identifier().is_none() || before == after)
    });
    if !shapes_unchanged {
        let paths = reconcile_paths(layer, glyph, imported).map_err(|error| {
            format!("glyph {}, layer {}: {error}", glyph.name(), layer.layer_id)
        })?;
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
    }
    if corners_changed || (!edited_corners.is_empty() && contour_indexing_changed) {
        sync_corner_hints(layer, glyph, &edited_corners);
    }
    Ok(())
}

fn is_corner_or_cap_hint<K>(hint: &BTreeMap<K, Plist>) -> bool
where
    K: std::borrow::Borrow<str> + Ord,
{
    matches!(
        hint.get("type")
            .or_else(|| hint.get("hint_type"))
            .and_then(Plist::as_str),
        Some("Corner" | "Cap")
    )
}

fn sync_corner_hints(layer: &mut Layer, glyph: &norad::Glyph, items: &[CornerComponent]) {
    layer.hints.retain(|hint| !is_corner_or_cap_hint(hint));
    for item in items {
        if let Some(hint) = corner_component_to_hint(item, glyph) {
            layer.hints.push(hint);
        }
    }
}

fn corner_component_to_hint<K>(
    item: &CornerComponent,
    glyph: &norad::Glyph,
) -> Option<BTreeMap<K, Plist>>
where
    K: From<&'static str> + Ord,
{
    let contour = glyph.contours.get(item.contour_index)?;
    let n = contour.points.len();
    if n == 0 || item.point_index >= n {
        return None;
    }
    // Closed contours rotated right by 1 on import; undo that shift for Glyphs indexing.
    let raw_pi = if contour.is_closed() {
        (item.point_index + n - 1) % n
    } else {
        item.point_index
    };
    let ci = i64::try_from(item.contour_index).ok()?;
    let pi = i64::try_from(raw_pi).ok()?;
    let mut dict = BTreeMap::new();
    dict.insert("name".into(), Plist::String(item.name.clone()));
    dict.insert(
        "origin".into(),
        Plist::Array(vec![Plist::Integer(ci), Plist::Integer(pi)]),
    );
    let (sx, sy) = item.scale;
    if (sx - 1.0).abs() > 1e-9 || (sy - 1.0).abs() > 1e-9 {
        dict.insert(
            "scale".into(),
            Plist::Array(vec![plist_scale_number(sx), plist_scale_number(sy)]),
        );
    }
    let options: i64 = match item.alignment {
        CornerAlignment::Left => 0,
        CornerAlignment::Right => 1,
        CornerAlignment::Center => 2,
        CornerAlignment::Unaligned => 3,
    };
    if options != 0 {
        dict.insert("options".into(), Plist::Integer(options));
    }
    let kind = match item.kind {
        CornerComponentKind::Corner => "Corner",
        CornerComponentKind::Cap => "Cap",
    };
    dict.insert("type".into(), Plist::String(kind.into()));
    Some(dict)
}

fn plist_scale_number(value: f64) -> Plist {
    const MAX_EXACT_F64_INT: f64 = 9_007_199_254_740_992.0;
    if (value - value.round()).abs() < 1e-9 && value.abs() <= MAX_EXACT_F64_INT {
        Plist::Integer(value.round() as i64)
    } else {
        Plist::Float(value)
    }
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
