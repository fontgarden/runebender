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
//! The rest of the file is kept as glyphslib reads it; a Glyphs 2 file is written as Glyphs 3.
//!
//! # Known gaps
//!
//! Basic alpha support; see also the shared gaps in [`super::foreign`] and what the import
//! does not read in [`super::glyphs_import`].
//!
//! - glyphslib lays out the file differently from Glyphs (arrays on one line, for
//!   example), so the first save of a single `.glyphs` file changes nearly every line in a
//!   diff. A package keeps the original bytes of every file Runebender did not change.
//! - Changed contours are rebuilt from the UFO glyph. Changed contours can lose node user data
//!   and path attributes.
//!   Hints referring to changed nodes may no longer identify the intended positions.
//! - Changed component transforms are decomposed into position, angle, scale and horizontal slant.
//!   Unchanged transforms and smart placement values are retained.
//! - Kerning groups come from the first master. Vertical kerning is not read or written.
//! - Right-to-left kerning is written back to `kerningRTL`.
//!   A pair keeps the table it came from; a new pair goes to `kerningRTL` when both of its
//!   sides are right-to-left glyphs of the original file, by the rule of
//!   [`super::glyphs_import`], or groups with such a glyph, and to `kerningLTR` otherwise.
//!   A glyph that is new in the working copy is a left-to-right glyph.
//! - Feature edits can update inline classes, prefixes and features that follow Glyphs record order.
//!   Existing external records can receive code edits when the package keeps layout code in files.
//! - Master ascenders, descenders, cap heights, x-heights and italic angles are merged.
//! - Tagged axis visibility, named instance styles, design locations, and removals are merged.
//!   Instance slots retain original Glyphs metadata and order across deletion and undo.
//! - Export flags, production names, supported GDEF categories and vertical advances are merged.
//! - A new master layer copies the first layer in the file as a template.
//! - Written files have not yet been opened in Glyphs itself.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use glyphslib::Font as GlyphsFont;
use glyphslib::common::{Attributes, NodeType};
use glyphslib::glyphs3::{
    Anchor, Component, Glyph, Glyphs3, Layer, Node, Path as GlyphsPath, Shape,
};

use crate::font::model::smart_components::{SMART_COMPONENT_VALUES_KEY, SmartComponentValues};

use super::foreign::{WorkingSource, same_anchors, same_shapes};
use super::glyphs_import::{
    BracketAlternate, PROJECTED_LAYER_PREFIX, bracket_alternates, glyph_metadata, is_backup_layer,
    kern_name, layer_to_norad, master_ufo_name, projected_layer, rtl_kern_name, rtl_kerning_glyphs,
    ufo_kerning,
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
            let GlyphsFont::Glyphs3(projected) = GlyphsFont::load_package_entries(&entries)
                .map_err(|error| error.to_string())?
                .upgrade()
            else {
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
        GlyphsFont::load(original)
    }
    .map_err(|error| format!("{}: {error}", original.display()))?
    .upgrade();
    let GlyphsFont::Glyphs3(mut font) = loaded else {
        return Err("Glyphs upgrade did not yield a Glyphs 3 font".into());
    };
    let mut changes = merge(&mut font, sources)?;
    if let Some(document) = designspace {
        changes.designspace = merge_designspace(&mut font, document)?;
    }
    if !external_features {
        let before = super::glyphs_import::feature_text(&font);
        if let Some(text) = edited_feature_text(sources, &before)? {
            merge_feature_records(&mut font, text)?;
            changes.features = true;
        }
    }
    GlyphsFont::Glyphs3(font)
        .save(stage)
        .map_err(|error| format!("{}: {error}", stage.display()))?;
    end_with_newlines(stage)?;
    if original.is_dir() {
        restore_unchanged_package_files(original, stage, &changes)?;
        for (relative, code) in external_updates {
            let path = stage.join(relative);
            std::fs::write(&path, code).map_err(|error| format!("{}: {error}", path.display()))?;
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

    let mut changed = false;
    let mut axis_names = Vec::new();
    for axis in &mut font.axes {
        let Some(working) = document.axes.iter().find(|working| working.tag == axis.tag) else {
            return Err(format!(
                "the working Designspace has no Glyphs axis {}",
                axis.tag
            ));
        };
        axis_names.push(working.name.as_str());
        changed |= axis.hidden != working.hidden;
        axis.hidden = working.hidden;
    }
    let Some(snapshot) = document
        .lib
        .get(INSTANCE_RECORDS)
        .and_then(plist::Value::as_string)
    else {
        return Ok(changed);
    };
    let original: Vec<Instance> = serde_json::from_str(snapshot)
        .map_err(|e| format!("invalid original Glyphs instances: {e}"))?;
    let mut by_slot = BTreeMap::new();
    for edited in &document.instances {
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
                let value = dimension
                    .xvalue
                    .filter(|value| value.is_finite())
                    .filter(|_| dimension.yvalue.is_none() && dimension.uservalue.is_none())
                    .ok_or_else(|| {
                        format!(
                            "Glyphs instance {} needs a design coordinate on {axis_name}",
                            instance.name
                        )
                    })?;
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
    if instances != font.instances {
        font.instances = instances;
        changed = true;
    }
    Ok(changed)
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

/// glyphslib writes every file of a package in its own layout; put back the original file
/// wherever Runebender changed nothing, so a version-controlled package shows only real edits.
fn restore_unchanged_package_files(
    original: &Path,
    stage: &Path,
    changes: &Changes,
) -> Result<(), String> {
    fn restore(
        dir: &Path,
        original: &Path,
        stage: &Path,
        changes: &Changes,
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

fn merge(font: &mut Glyphs3, sources: &[WorkingSource]) -> Result<Changes, String> {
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
    let original = font.clone();
    changes.master_metrics = merge_master_metrics(font, &masters)?;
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
            match position {
                Some(at) => {
                    let imported = before.and_then(|before| {
                        layer_to_norad(&original, before, &glyph.layers[at]).ok()
                    });
                    apply(&mut glyph.layers[at], edited, imported.as_ref());
                }
                None => {
                    let mut layer = blank_layer(
                        template
                            .as_ref()
                            .ok_or("the Glyphs file has no layer to copy")?,
                        master,
                    );
                    apply(&mut layer, edited, None);
                    glyph.layers.push(layer);
                }
            }
            sync_backup_layers(&original, before, glyph, master, working, template.as_ref());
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
                    apply(layer, edited, imported.as_ref());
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
                apply_bracket_layer(&original, glyph, bracket, master, edited);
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
                    rtl_side(&left) && rtl_side(&right)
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

fn apply_bracket_layer(
    original: &Glyphs3,
    glyph: &mut Glyph,
    bracket: &BracketAlternate<'_>,
    master: &str,
    edited: &norad::Glyph,
) {
    if let Some(before) = bracket.layers.get(master) {
        if let Some(layer) = glyph
            .layers
            .iter_mut()
            .find(|layer| layer.layer_id == before.layer_id)
        {
            let imported = layer_to_norad(original, bracket.glyph, before).ok();
            apply(layer, edited, imported.as_ref());
        }
        return;
    }
    let Some(fallback) = bracket
        .glyph
        .layers
        .iter()
        .find(|layer| layer.layer_id == master)
    else {
        return;
    };
    let Some(example) = bracket.layers.values().next() else {
        return;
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
        return;
    }
    let mut layer = fallback.clone();
    layer.layer_id = backup_layer_id(master, &glyph.name, &bracket.name);
    layer.associated_master_id = Some(master.to_owned());
    layer.attr.clone_from(&example.attr);
    layer.name.clone_from(&example.name);
    apply(&mut layer, edited, imported.as_ref());
    glyph.layers.push(layer);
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
) {
    let name = glyph.name.clone();
    let default_name = working.font.default_layer().name().to_string();
    let mut kept: HashSet<String> = HashSet::new();
    let reserved = |name: &str| {
        name == default_name
            || name == "public.background"
            || name.eq_ignore_ascii_case("background")
            || name.starts_with("com.runebender.proposal.")
            || name.starts_with(PROJECTED_LAYER_PREFIX)
            || name.starts_with(['{', '[', ']'])
    };
    for ufo_layer in working.font.layers.iter() {
        let layer_name = ufo_layer.name().to_string();
        if reserved(&layer_name) {
            continue;
        }
        let Some(edited) = ufo_layer.get_glyph(name.as_str()) else {
            continue;
        };
        kept.insert(layer_name.clone());
        let position = glyph.layers.iter().position(|layer| {
            is_backup_layer(layer, master) && layer.name.as_deref() == Some(layer_name.as_str())
        });
        match position {
            Some(at) => {
                let imported = before
                    .and_then(|before| layer_to_norad(original, before, &glyph.layers[at]).ok());
                apply(&mut glyph.layers[at], edited, imported.as_ref());
            }
            None => {
                let Some(template) = template else {
                    continue;
                };
                let mut layer = blank_layer(template, master);
                layer.layer_id = backup_layer_id(master, &name, &layer_name);
                layer.associated_master_id = Some(master.to_owned());
                layer.name = Some(layer_name);
                apply(&mut layer, edited, None);
                glyph.layers.push(layer);
            }
        }
    }
    // A backup layer that was read on open and is gone from the UFO was deleted.
    glyph.layers.retain(|layer| {
        !is_backup_layer(layer, master)
            || layer
                .name
                .as_ref()
                .is_some_and(|name| reserved(name) || kept.contains(name))
            || before.is_none_or(|before| layer_to_norad(original, before, layer).is_err())
    });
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

/// Apply the fields the UFO can express without rebuilding unrelated Glyphs records.
fn apply(layer: &mut Layer, glyph: &norad::Glyph, imported: Option<&norad::Glyph>) {
    layer.width = narrow(glyph.width);
    if imported.map_or(0.0, |old| old.height) != glyph.height {
        layer.vert_width = Some(narrow(glyph.height));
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
    }) {
        return;
    }
    let previous = std::mem::take(&mut layer.shapes);
    let original_paths = previous.iter().filter_map(|shape| match shape {
        Shape::Path(path) => Some(path),
        _ => None,
    });
    let paths = glyph
        .contours
        .iter()
        .zip(original_paths.map(Some).chain(std::iter::repeat(None)))
        .enumerate()
        .map(|(index, (contour, original))| {
            if let Some(original) = original
                && imported.and_then(|glyph| glyph.contours.get(index)) == Some(contour)
            {
                return Shape::Path(original.clone());
            }
            let closed = contour
                .points
                .first()
                .is_some_and(|point| point.typ != norad::PointType::Move);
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
            // Glyphs keeps a closed contour's first node last.
            if closed {
                nodes.rotate_left(1);
            }
            Shape::Path(GlyphsPath {
                attr: BTreeMap::default(),
                closed,
                nodes,
            })
        });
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
    let mut paths = paths;
    let mut components = components;
    let mut shapes = Vec::new();
    for original in &previous {
        match original {
            Shape::Path(_) => shapes.extend(paths.next()),
            Shape::Component(_) => shapes.extend(components.next()),
            Shape::Image(_) | Shape::ShapeGroup(_) => shapes.push(original.clone()),
        }
    }
    shapes.extend(paths);
    shapes.extend(components);
    layer.shapes = shapes;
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
        let changes = merge(&mut font, &sources).unwrap();
        assert!(changes.master_metrics);
        assert_eq!(font.metrics.len(), 1);
        assert_eq!(font.masters[0].metric_values[0].pos, 850.0);
        assert_eq!(font.masters[0].metric_values[0].over, 12.0);
    }

    #[test]
    fn an_unedited_working_copy_changes_nothing() {
        let (mut font, sources) = convert("same");
        let original = font.clone();
        let changes = merge(&mut font, &sources).unwrap();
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
        merge(&mut font, &sources).unwrap();
        assert_eq!(font, expected);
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
        merge(&mut font, &sources).unwrap();
        assert_eq!(font, expected, "a width edit changes only the width");

        sources[0]
            .font
            .default_layer_mut()
            .get_glyph_mut("A")
            .unwrap()
            .anchors[0]
            .x = 60.0;
        expected.glyphs[0].layers[0].anchors[0].pos.0 = 60.0;
        merge(&mut font, &sources).unwrap();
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
        let changes = merge(&mut font, &sources).unwrap();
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
        merge(&mut font, &sources).unwrap();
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
        merge(&mut font, &sources).unwrap();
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
        let changes = merge(&mut font, &sources).unwrap();
        assert_eq!(font, before);
        assert!(!changes.glyph_set);

        let layer = sources[0].font.default_layer_mut();
        layer.remove_glyph("B");
        layer.insert_glyph(norad::Glyph::new("New"));
        merge(&mut font, &sources).unwrap();
        assert!(!font.glyphs.iter().any(|glyph| glyph.name == "B"));
        assert!(font.glyphs.iter().any(|glyph| glyph.name == "New"));

        // Deleting the base on the previous save made Composite unimportable now,
        // but the original imported inventory still identifies its deletion.
        let layer = sources[0].font.default_layer_mut();
        layer.remove_glyph("Composite");
        layer.remove_glyph("New");
        merge(&mut font, &sources).unwrap();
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
        merge(&mut font, &sources).unwrap();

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
        let changes = merge(&mut font, &sources).unwrap();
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
        let changes = merge(&mut font, &sources).unwrap();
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
}
