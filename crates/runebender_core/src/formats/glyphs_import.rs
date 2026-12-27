// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Import Glyphs sources (.glyphs and .glyphspackage, Glyphs 2 or 3)
//! by converting them to an in-memory UFO + designspace file set.
//!
//! Stage 1 of Glyphs support: the editor's existing UFO/designspace
//! load pipeline stays the single ingestion path. A .glyphs file is
//! translated into the same shape before it ever reaches the
//! loader: per-master UFOs and, for multi-master fonts, a
//! designspace. Saving back to the Glyphs source is
//! [`super::glyphs_export`]'s job.
//!
//! Scope: outlines, components (position/rotation/scale), anchors,
//! widths, unicodes, per-master vertical metrics, kerning + kerning
//! groups, left-to-right and right-to-left. Conversion choices follow glyphsLib where a
//! convention exists: closed-contour node rotation, kern-group naming,
//! italic-angle sign, and the right-to-left kerning of Glyphs 3.
//!
//! # Right-to-left kerning
//!
//! Glyphs 3 stores right-to-left pairs in `kerningRTL`, in logical order, with the first
//! side as `@MMK_R_` and the second as `@MMK_L_`.
//! UFO kerning has one table in logical order, so the import merges both, as glyphsLib 6
//! does: `@MMK_R_x` first becomes `public.kern1.x` and `@MMK_L_y` second becomes
//! `public.kern2.y`, and a right-to-left pair wins over a left-to-right pair with the same
//! sides.
//! A glyph that `kerningRTL` names, directly or through a group, is a right-to-left glyph:
//! its left group (`kernLeft`) becomes its `public.kern1` group and its right group its
//! `public.kern2` group, the opposite of a left-to-right glyph.
//! As in glyphsLib, a glyph therefore cannot be kerned through its groups in both
//! directions.
//!
//! # Known gaps
//!
//! - Master layer backgrounds are read as the UFO `public.background` layer and written back
//!   when added, edited, or cleared. Backgrounds on non-master layers are not read.
//! - Backup layers of a master are read as UFO layers, with distinct names when a glyph
//!   has several backups of the same name.
//! - Feature records are projected into shared UFO feature text.
//! - Open reports unsupported source data and failed glyphs.

use std::collections::{BTreeMap, HashSet};

use glyphslib::Font as GlyphsFont;
use glyphslib::common::{CustomParameter, NodeType};
use glyphslib::glyphs3::{Glyph, Glyphs3, Layer, Master, MetricType, Shape};
use serde::Serialize;

use crate::font::model::smart_components::{
    SmartComponentAxes, SmartComponentPole, SmartComponentValues,
};

#[derive(Debug, Serialize)]
/// One generated file of the converted UFO or designspace set.
pub struct ConvertedFile {
    /// Path relative to the output root, for example `Family-Regular.ufo/glyphs/A_.glif`.
    pub path: String,
    /// The full text content of the file.
    pub text: String,
}

#[derive(Debug, Serialize)]
/// The output of converting a Glyphs source: files to load plus warnings.
pub struct ConversionResult {
    /// The family name from the Glyphs source.
    pub family_name: String,
    /// Every generated file, one UFO per master plus a designspace for multi-master fonts.
    pub files: Vec<ConvertedFile>,
    /// Non-fatal problems met during conversion, such as skipped layers or features.
    pub warnings: Vec<String>,
}

/// Convert a single-file `.glyphs` source.
pub fn glyphs_to_ufo_files(glyphs_text: &str) -> Result<ConversionResult, String> {
    let font =
        super::glyphs_codec::parse(glyphs_text).map_err(|e| format!("parse .glyphs: {e}"))?;
    convert(font, ImportMode::Salvage)
}

/// Convert a `.glyphspackage` from its files, keyed by path relative to
/// the package root: `fontinfo.plist`, `order.plist`, the optional
/// `UIState.plist`, and `glyphs/<name>.glyph`.
///
/// Taking the entries rather than a directory keeps this usable where
/// there is no filesystem to read, which is what the browser build
/// needs.
pub fn glyphs_package_to_ufo_files(
    entries: &std::collections::HashMap<String, String>,
) -> Result<ConversionResult, String> {
    if !entries.keys().any(|k| k.ends_with("fontinfo.plist")) {
        return Err("no fontinfo.plist in .glyphspackage".into());
    }
    let font = GlyphsFont::load_package_entries(entries)
        .map_err(|e| format!("parse .glyphspackage: {e}"))?;
    convert(font, ImportMode::Salvage)
}

// Low-level conversion supports recovering partial files for inspection.
// A document used for editing, preflight or export must never silently lose an output layer.
#[derive(Clone, Copy)]
enum ImportMode {
    Salvage,
    Document,
}

pub(super) fn open_glyphs(text: &str) -> Result<ConversionResult, String> {
    let font = super::glyphs_codec::parse(text).map_err(|e| format!("parse .glyphs: {e}"))?;
    convert(font, ImportMode::Document)
}

pub(super) fn open_package(
    entries: &std::collections::HashMap<String, String>,
) -> Result<ConversionResult, String> {
    let font = GlyphsFont::load_package_entries(entries)
        .map_err(|e| format!("parse .glyphspackage: {e}"))?;
    convert(font, ImportMode::Document)
}

/// Keep import and write-back on the same projection of Glyphs 2 design coordinates.
pub(super) fn upgrade_source(font: GlyphsFont) -> GlyphsFont {
    let GlyphsFont::Glyphs2(legacy) = &font else {
        return font;
    };
    let GlyphsFont::Glyphs3(mut upgraded) = font.upgrade() else {
        return font;
    };
    // glyphslib 0.4.1 emits one surplus coordinate and uses Axis Location (user
    // space) in place of the instance's interpolation coefficients (design space).
    // Remove this workaround when its upgrade preserves both sets independently.
    let count = upgraded.axes.len();
    let implicit_width = count == 1
        && upgraded.axes[0].tag == "wdth"
        && !legacy.custom_parameters.iter().any(|p| p.name == "Axes");
    for (master, original) in upgraded.masters.iter_mut().zip(&legacy.masters) {
        master.axes_values.truncate(count);
        if implicit_width {
            if let Some(first) = master.axes_values.first_mut() {
                *first = original.width_value as f32;
            } else {
                master.axes_values.push(original.width_value as f32);
            }
        }
        if !original.name.is_empty() {
            master.name.clone_from(&original.name);
        } else if master.name.trim().is_empty() {
            master.name = "Regular".into();
        }
    }
    for (instance, original) in upgraded.instances.iter_mut().zip(&legacy.instances) {
        instance.axes_values = [
            original.weight_value,
            original.width_value,
            original.custom_value,
            original.custom_value_1,
            original.custom_value_2,
            original.custom_value_3,
        ]
        .into_iter()
        .skip(usize::from(implicit_width))
        .take(count)
        .collect();
        // Both spellings occur in production Glyphs 2 sources.
        instance.width_class = match original.width_class.as_deref() {
            Some("SemiCondensed") => Some(4),
            Some("SemiExpanded") => Some(6),
            _ => instance.width_class,
        };
    }
    GlyphsFont::Glyphs3(upgraded)
}

fn convert(font: GlyphsFont, mode: ImportMode) -> Result<ConversionResult, String> {
    let font = upgrade_source(font);
    let font: &Glyphs3 = match &font {
        GlyphsFont::Glyphs3(f) => f,
        GlyphsFont::Glyphs2(_) => return Err("internal: upgrade did not yield Glyphs 3".into()),
    };
    if font.masters.is_empty() {
        return Err("no masters in the Glyphs source".into());
    }
    let mut identifiers = HashSet::new();
    if font
        .masters
        .iter()
        .any(|master| !identifiers.insert(&master.id))
    {
        return Err("duplicate master IDs in the Glyphs source".into());
    }

    let mut files = Vec::new();
    let mut warnings = import_warnings(font);
    let family = font.family_name.trim();
    let family = if family.is_empty() {
        "Untitled"
    } else {
        family
    };
    let features = feature_text(font);
    let brackets = bracket_alternates(font);
    let mut brace_sources = BTreeMap::new();
    for master in &font.masters {
        let master_name = master_display_name(font, master);
        let ufo_dir = master_ufo_name(font, master);

        if !features.is_empty() {
            files.push(ConvertedFile {
                path: format!("{ufo_dir}/features.fea"),
                text: features.clone(),
            });
        }

        // metainfo + layercontents make the synthesized UFO honest.
        files.push(ConvertedFile {
            path: format!("{ufo_dir}/metainfo.plist"),
            text: plist_doc(
                "<dict>\n  <key>creator</key>\n  <string>org.runebender.glyphs-import</string>\n  <key>formatVersion</key>\n  <integer>3</integer>\n</dict>",
            ),
        });

        files.push(ConvertedFile {
            path: format!("{ufo_dir}/fontinfo.plist"),
            text: fontinfo_plist(font, master, family, &master_name),
        });

        // Glyphs for this master's main layer and master background layer.
        let mut existing = HashSet::new();
        let mut contents = String::new();
        let mut imported = Vec::new();
        let mut public_background: Vec<(&str, String)> = Vec::new();
        for glyph in &font.glyphs {
            let Some(layer) = glyph
                .layers
                .iter()
                .find(|l| l.layer_id == master.id && l.associated_master_id.is_none())
                .or_else(|| glyph.layers.iter().find(|l| l.layer_id == master.id))
            else {
                continue;
            };
            match layer_to_glif(font, glyph, layer) {
                Ok(xml) => {
                    imported.push(glyph.name.as_str());
                    let file_name =
                        norad::user_name_to_file_name(&glyph.name, "", ".glif", |candidate| {
                            !existing.contains(candidate)
                        });
                    let file_name = file_name.to_string_lossy().to_string();
                    existing.insert(file_name.clone());
                    contents.push_str(&format!(
                        "  <key>{}</key>\n  <string>{}</string>\n",
                        xml_escape(&glyph.name),
                        xml_escape(&file_name)
                    ));
                    files.push(ConvertedFile {
                        path: format!("{ufo_dir}/glyphs/{file_name}"),
                        text: xml,
                    });
                    if let Some(background) = layer
                        .background
                        .as_deref()
                        .filter(|bg| has_background_content(bg))
                    {
                        match background_layer_to_norad(font, glyph, background)
                            .and_then(|out| encode_glif(&out))
                        {
                            Ok(bg_xml) => {
                                public_background.push((glyph.name.as_str(), bg_xml));
                            }
                            Err(e) => warnings
                                .push(format!("{} ({master_name}, background): {e}", glyph.name)),
                        }
                    }
                }
                Err(e) if glyph.export && matches!(mode, ImportMode::Document) => {
                    return Err(format!(
                        "glyphs.import.layer: {} ({master_name}, {}): {e}",
                        glyph.name, layer.layer_id
                    ));
                }
                Err(e) => warnings.push(format!("{} ({master_name}): {e}", glyph.name)),
            }
        }
        for bracket in &brackets {
            let Some(layer) = bracket
                .layers
                .get(master.id.as_str())
                .copied()
                .or_else(|| master_layer(bracket.glyph, &master.id))
            else {
                continue;
            };
            let mut alternate = layer_to_norad_named(font, bracket.glyph, layer, &bracket.name)
                .map_err(|e| {
                    format!(
                        "glyphs.import.layer: {} ({master_name}, {}): {e}",
                        bracket.name, layer.layer_id
                    )
                })?;
            alternate.codepoints = norad::Codepoints::default();
            let file_name =
                norad::user_name_to_file_name(&bracket.name, "", ".glif", |candidate| {
                    !existing.contains(candidate)
                })
                .to_string_lossy()
                .into_owned();
            existing.insert(file_name.clone());
            contents.push_str(&format!(
                "  <key>{}</key>\n  <string>{}</string>\n",
                xml_escape(&bracket.name),
                xml_escape(&file_name)
            ));
            files.push(ConvertedFile {
                path: format!("{ufo_dir}/glyphs/{file_name}"),
                text: encode_glif(&alternate)?,
            });
        }
        let mut metadata = norad::Font::new();
        let glyphs: Vec<_> = font
            .glyphs
            .iter()
            .map(|glyph| (glyph.name.as_str(), glyph_metadata(glyph)))
            .collect();
        crate::font::model::glyph_metadata::write_source_glyph_metadata_to_ufo(
            &mut metadata,
            glyphs.iter().map(|(name, value)| (*name, value)),
        )
        .map_err(|error| error.to_string())?;
        let mut lib = metadata.lib;
        super::metadata::lib_keys::mark_glyphs_metadata_projection(&mut lib);
        // Match glyphs2fontir's handling of the default master's ufo2ft filters.
        if master
            .user_data
            .get("com.github.googlei18n.ufo2ft.filters")
            .and_then(|filters| filters.as_array())
            .is_some_and(|filters| {
                filters.iter().any(|filter| {
                    filter
                        .as_dict()
                        .and_then(|fields| fields.get("name"))
                        .and_then(|name| name.as_str())
                        == Some("flattenComponents")
                })
            })
        {
            super::metadata::lib_keys::mark_flatten_components(&mut lib);
        }
        let names: plist::Dictionary = font
            .glyphs
            .iter()
            .filter_map(|glyph| {
                Some((
                    glyph.name.clone(),
                    plist::Value::String(glyph.production.as_ref()?.clone()),
                ))
            })
            .collect();
        if !names.is_empty() {
            lib.insert(super::metadata::lib_keys::PSNAMES_KEY.into(), names.into());
        }
        super::metadata::lib_keys::write_foreign_glyphs(
            &mut lib,
            imported,
            font.glyphs.iter().map(|glyph| glyph.name.as_str()),
        );
        let mut bytes = Vec::new();
        plist::to_writer_xml(&mut bytes, &lib).map_err(|error| error.to_string())?;
        files.push(ConvertedFile {
            path: format!("{ufo_dir}/lib.plist"),
            text: String::from_utf8(bytes).map_err(|error| error.to_string())?,
        });
        files.push(ConvertedFile {
            path: format!("{ufo_dir}/glyphs/contents.plist"),
            text: plist_doc(&format!("<dict>\n{contents}</dict>")),
        });

        // Keep ordinary backup names, including ones that could otherwise be used as aliases.
        let backup_names: HashSet<_> = font
            .glyphs
            .iter()
            .flat_map(|glyph| &glyph.layers)
            .filter(|layer| is_backup_layer(layer, &master.id))
            .filter_map(|layer| layer.name.as_deref())
            .collect();
        let mut backups: BTreeMap<String, Vec<(&str, String)>> = BTreeMap::new();
        for glyph in &font.glyphs {
            let mut used_names = HashSet::new();
            for layer in &glyph.layers {
                let (mut name, brace, backup) =
                    if let Some((name, brace)) = projected_layer(font, master, layer) {
                        (name, brace, None)
                    } else if let Some(name) = layer
                        .name
                        .as_deref()
                        .filter(|_| is_backup_layer(layer, &master.id))
                    {
                        (name.to_owned(), None, Some(name))
                    } else {
                        continue;
                    };
                if let Some(original_name) = backup
                    && used_names.contains(&name)
                {
                    name = (2_u64..)
                        .map(|index| format!("{original_name} ({index})"))
                        .find(|name| {
                            !backup_names.contains(name.as_str()) && !used_names.contains(name)
                        })
                        .expect("there is an unused suffix");
                }
                let glif = layer_to_norad(font, glyph, layer).and_then(|mut out| {
                    if let Some(original_name) = backup {
                        super::metadata::lib_keys::write_glyphs_backup_layer(
                            &mut out,
                            &name,
                            &master.id,
                            &layer.layer_id,
                            original_name,
                        );
                    }
                    encode_glif(&out)
                });
                match glif {
                    Ok(xml) => {
                        if !used_names.insert(name.clone()) {
                            return Err(format!(
                                "{} has more than one layer at {name}",
                                glyph.name
                            ));
                        }
                        if let Some(location) = brace {
                            brace_sources.insert((master.id.clone(), name.clone()), location);
                        }
                        backups.entry(name).or_default().push((&glyph.name, xml));
                    }
                    Err(e) => {
                        if backup.is_none() && glyph.export && matches!(mode, ImportMode::Document)
                        {
                            return Err(format!(
                                "glyphs.import.layer: {} ({master_name}, layer {name}): {e}",
                                glyph.name
                            ));
                        }
                        warnings.push(format!("{} ({master_name}, layer {name}): {e}", glyph.name));
                    }
                }
            }
        }
        let mut layer_rows = String::from(
            "  <array>\n    <string>public.default</string>\n    <string>glyphs</string>\n  </array>\n",
        );
        let mut layer_dirs = HashSet::from(["glyphs".to_owned()]);
        let extra_layers = (!public_background.is_empty())
            .then(|| ("public.background".to_owned(), public_background))
            .into_iter()
            .chain(backups);
        for (layer_name, glyphs) in extra_layers {
            let dir = norad::user_name_to_file_name(&layer_name, "glyphs.", "", |candidate| {
                !layer_dirs.contains(candidate)
            })
            .to_string_lossy()
            .to_string();
            layer_dirs.insert(dir.clone());
            layer_rows.push_str(&format!(
                "  <array>\n    <string>{}</string>\n    <string>{}</string>\n  </array>\n",
                xml_escape(&layer_name),
                xml_escape(&dir)
            ));
            let mut existing = HashSet::new();
            let mut contents = String::new();
            for (glyph_name, xml) in glyphs {
                let file_name =
                    norad::user_name_to_file_name(glyph_name, "", ".glif", |candidate| {
                        !existing.contains(candidate)
                    })
                    .to_string_lossy()
                    .to_string();
                existing.insert(file_name.clone());
                contents.push_str(&format!(
                    "  <key>{}</key>\n  <string>{}</string>\n",
                    xml_escape(glyph_name),
                    xml_escape(&file_name)
                ));
                files.push(ConvertedFile {
                    path: format!("{ufo_dir}/{dir}/{file_name}"),
                    text: xml,
                });
            }
            files.push(ConvertedFile {
                path: format!("{ufo_dir}/{dir}/contents.plist"),
                text: plist_doc(&format!("<dict>\n{contents}</dict>")),
            });
        }
        files.push(ConvertedFile {
            path: format!("{ufo_dir}/layercontents.plist"),
            text: plist_doc(&format!("<array>\n{layer_rows}</array>")),
        });

        // Kerning groups + per-master kerning, both directions in one table.
        files.push(ConvertedFile {
            path: format!("{ufo_dir}/groups.plist"),
            text: groups_plist(font),
        });
        if let Some(kerning) = ufo_kerning(font, &master.id) {
            files.push(ConvertedFile {
                path: format!("{ufo_dir}/kerning.plist"),
                text: kerning_plist(&kerning),
            });
        }
    }

    if font.masters.len() > 1
        || !brace_sources.is_empty()
        || !brackets.is_empty()
        || (!font.axes.is_empty() && named_instances(font).next().is_some())
    {
        let family_compact = compact_family(family);
        files.push(ConvertedFile {
            path: format!("{family_compact}.designspace"),
            text: designspace_xml(font, family, &brace_sources, &brackets),
        });
    }

    Ok(ConversionResult {
        family_name: family.to_string(),
        files,
        warnings,
    })
}

pub(super) fn glyph_metadata(
    glyph: &Glyph,
) -> crate::font::model::glyph_metadata::CanonicalSourceGlyphMetadata {
    use crate::font::model::glyph_metadata::{CanonicalSourceGlyphMetadata, OpenTypeGlyphCategory};

    let category = match (glyph.category.as_deref(), glyph.subcategory.as_deref()) {
        (Some("Mark"), _) => Some(OpenTypeGlyphCategory::Mark),
        (_, Some("Ligature")) => Some(OpenTypeGlyphCategory::Ligature),
        (Some("Component"), _) => Some(OpenTypeGlyphCategory::Component),
        (Some("Letter"), _) => Some(OpenTypeGlyphCategory::Base),
        _ => None,
    };
    CanonicalSourceGlyphMetadata::new(glyph.export, category)
}

/// Project enabled Glyphs layout records into one UFO feature source.
pub(crate) fn feature_text(font: &Glyphs3) -> String {
    use std::fmt::Write as _;
    let mut text = String::new();
    for class in font.classes.iter().filter(|class| !class.disabled) {
        writeln!(
            text,
            "@{} = [\n{}\n];",
            class.name.trim_start_matches('@'),
            class.code
        )
        .expect("writing to a String succeeds");
    }
    for prefix in font
        .feature_prefixes
        .iter()
        .filter(|prefix| !prefix.disabled)
    {
        writeln!(text, "{}", prefix.code).expect("writing to a String succeeds");
    }
    for feature in font.features.iter().filter(|feature| !feature.disabled) {
        writeln!(
            text,
            "feature {0} {{\n{1}\n}} {0};",
            feature.tag, feature.code
        )
        .expect("writing to a String succeeds");
    }
    text
}

/// Inventory source data whose omission changes what the working copy can show or export.
fn import_warnings(font: &Glyphs3) -> Vec<String> {
    let mut warnings = Vec::new();
    let mut counts = BTreeMap::from([
        (
            "vertical kerning pairs",
            font.kerning_vertical
                .values()
                .flat_map(|master| master.values())
                .map(BTreeMap::len)
                .sum(),
        ),
        (
            "guides",
            font.masters.iter().map(|master| master.guides.len()).sum(),
        ),
        (
            "custom parameters",
            font.custom_parameters
                .iter()
                .chain(
                    font.masters
                        .iter()
                        .flat_map(|master| &master.custom_parameters),
                )
                .chain(
                    font.instances
                        .iter()
                        .flat_map(|instance| &instance.custom_parameters),
                )
                .filter(|parameter| {
                    !parameter.disabled
                        && !matches!(
                            parameter.name.as_str(),
                            "Variable Font Origin"
                                | "Variation Font Origin"
                                | "Axis Location"
                                | "Virtual Master"
                                | "Use Typo Metrics"
                                | "fsType"
                                | "typoAscender"
                                | "typoDescender"
                                | "typoLineGap"
                                | "hheaAscender"
                                | "hheaDescender"
                                | "hheaLineGap"
                                | "winAscent"
                                | "winDescent"
                                | "panose"
                                | "isFixedPitch"
                                | "vendorID"
                                | "Write DisplayStrings"
                                | "Disable Last Change"
                                | "Export STAT Table"
                                | "Elidable STAT Axis Value Name"
                                | "Style Name as STAT entry"
                        )
                })
                .count(),
        ),
    ]);
    for glyph in &font.glyphs {
        for layer in &glyph.layers {
            *counts.entry("hints").or_default() += layer.hints.len();
            *counts.entry("guides").or_default() += layer.guides.len();
            let is_master_layer = font.masters.iter().any(|master| {
                layer.layer_id == master.id
                    && layer
                        .associated_master_id
                        .as_deref()
                        .is_none_or(|id| id == master.id)
            });
            if !is_master_layer && layer.background.is_some() {
                *counts.entry("backgrounds").or_default() += 1;
            }
            *counts.entry("outline images and shape groups").or_default() += layer
                .shapes
                .iter()
                .filter(|shape| matches!(shape, Shape::Image(_) | Shape::ShapeGroup(_)))
                .count();
            if let Some(master) = &layer.associated_master_id
                && master != &layer.layer_id
                && !is_backup_layer(layer, master)
            {
                if font
                    .masters
                    .iter()
                    .find(|candidate| &candidate.id == master)
                    .is_some_and(|master| {
                        projected_layer(font, master, layer).is_some()
                            || bracket_bounds(font, layer).is_some()
                    })
                {
                    continue;
                }
                let name = layer.name.as_deref().unwrap_or_default().trim();
                let kind = if layer.attr.contains_key("coordinates") || name.starts_with('{') {
                    "brace layers"
                } else if layer.attr.contains_key("axisRules") || name.starts_with(['[', ']']) {
                    "bracket layers"
                } else {
                    "other special layers"
                };
                *counts.entry(kind).or_default() += 1;
            }
        }
    }
    let omitted = counts
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .map(|(kind, count)| format!("{kind} ({count})"))
        .collect::<Vec<_>>();
    if !omitted.is_empty() {
        warnings.push(format!(
            "Glyphs data omitted from the working copy: {}.",
            omitted.join(", ")
        ));
    }
    warnings
}

/// The working-copy UFO a Glyphs master converts to, such as `Family-Regular.ufo`.
pub(crate) fn master_ufo_name(font: &Glyphs3, master: &Master) -> String {
    let family = font.family_name.trim();
    let family = if family.is_empty() {
        "Untitled"
    } else {
        family
    };
    let style = compact(&master_display_name(font, master));
    let mut stem = format!("{}-{style}", compact_family(family));
    if font.masters.iter().any(|other| {
        other.id != master.id
            && compact(&master_display_name(font, other)).eq_ignore_ascii_case(&style)
    }) {
        let index = font
            .masters
            .iter()
            .position(|other| other.id == master.id)
            .expect("a named master belongs to the font");
        stem.push_str(&format!(".master-{index}"));
    }
    format!("{stem}.ufo")
}

fn compact(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
        .collect()
}

fn compact_family(family: &str) -> String {
    let stem = compact(family);
    if stem.is_empty() {
        "Untitled".into()
    } else {
        stem
    }
}

fn master_display_name(font: &Glyphs3, master: &Master) -> String {
    if !master.name.trim().is_empty() {
        return master.name.trim().to_string();
    }
    // An unnamed master can coincide with a single authored instance.
    // Prefer its style over exposing a coordinate like "400" in compiled names.
    if !master.axes_values.is_empty() {
        let mut matches = named_instances(font)
            .filter(|(_, instance)| instance.axes_values == master.axes_values)
            .map(|(_, instance)| instance.name.trim())
            .filter(|name| !name.is_empty());
        if let Some(name) = matches.next()
            && matches.next().is_none()
        {
            return name.to_owned();
        }
    }
    // Fall back to a location-derived label so multi-master fonts
    // without names still get distinct UFO directories.
    let index = font
        .masters
        .iter()
        .position(|m| m.id == master.id)
        .unwrap_or(0);
    if master.axes_values.is_empty() {
        format!("Master{index}")
    } else {
        master
            .axes_values
            .iter()
            .map(|v| fmt_f32(*v))
            .collect::<Vec<_>>()
            .join("-")
    }
}

fn metric_value(font: &Glyphs3, master: &Master, wanted: MetricType) -> Option<f32> {
    font.metrics
        .iter()
        .position(|m| m.metric_type.as_ref() == Some(&wanted))
        .and_then(|i| master.metric_values.get(i))
        .map(|v| v.pos)
}

fn fontinfo_plist(font: &Glyphs3, master: &Master, family: &str, master_name: &str) -> String {
    let mut body = String::from("<dict>\n");
    let mut push_str = |key: &str, value: &str| {
        body.push_str(&format!(
            "  <key>{key}</key>\n  <string>{}</string>\n",
            xml_escape(value)
        ));
    };
    push_str("familyName", family);
    push_str("styleName", master_name);
    use glyphslib::glyphs3::{
        LocalizedPropertyKey as Localized, Property, SingularPropertyKey as Singular,
    };
    let mut properties = BTreeMap::new();
    for property in &font.properties {
        match property {
            Property::SingularProperty { key, value } => {
                let key = match key {
                    Singular::Designer => "openTypeNameDesigner",
                    Singular::Manufacturer => "openTypeNameManufacturer",
                    Singular::DesignerUrl => "openTypeNameDesignerURL",
                    Singular::ManufacturerUrl => "openTypeNameManufacturerURL",
                    Singular::LicenseUrl => "openTypeNameLicenseURL",
                    _ => continue,
                };
                properties.entry(key).or_insert(value.as_str());
            }
            Property::LocalizedProperty { key, values } => {
                let key = match key {
                    Localized::Copyrights => "copyright",
                    Localized::Designers => "openTypeNameDesigner",
                    Localized::Manufacturers => "openTypeNameManufacturer",
                    Localized::Licenses => "openTypeNameLicense",
                    Localized::Trademarks => "trademark",
                    Localized::Descriptions => "openTypeNameDescription",
                    _ => continue,
                };
                if let Some(value) = values
                    .iter()
                    .find(|value| value.language == "dflt")
                    .or_else(|| values.first())
                {
                    properties.insert(key, value.value.as_str());
                }
            }
            Property::Junk(_) => {}
        }
    }
    for (key, value) in properties {
        push_str(key, value);
    }
    body.push_str(&format!(
        "  <key>versionMajor</key><integer>{}</integer>\n  <key>versionMinor</key><integer>{}</integer>\n",
        font.version.major, font.version.minor.max(0)
    ));
    let push_num = |body: &mut String, key: &str, value: f64| {
        body.push_str(&format!(
            "  <key>{key}</key>\n  <real>{}</real>\n",
            fmt_f64(value)
        ));
    };
    push_num(&mut body, "unitsPerEm", font.units_per_em as f64);
    let upm = font.units_per_em as f32;
    let ascender = metric_value(font, master, MetricType::Ascender).unwrap_or(upm * 0.8);
    let descender = metric_value(font, master, MetricType::Descender).unwrap_or(-(upm * 0.2));
    push_num(&mut body, "ascender", ascender as f64);
    push_num(&mut body, "descender", descender as f64);
    if let Some(v) = metric_value(font, master, MetricType::XHeight) {
        push_num(&mut body, "xHeight", v as f64);
    }
    if let Some(v) = metric_value(font, master, MetricType::CapHeight) {
        push_num(&mut body, "capHeight", v as f64);
    }
    if let Some(v) = metric_value(font, master, MetricType::ItalicAngle)
        && v != 0.0
    {
        // Glyphs stores the slant clockwise; UFO italicAngle is
        // counter-clockwise (glyphsLib negates the same way).
        push_num(&mut body, "italicAngle", -v as f64);
    }
    let parameter = |name| {
        master
            .custom_parameters
            .iter()
            .chain(&font.custom_parameters)
            .find(|parameter| !parameter.disabled && parameter.name == name)
    };
    for (source, target) in [
        ("typoAscender", "openTypeOS2TypoAscender"),
        ("typoDescender", "openTypeOS2TypoDescender"),
        ("typoLineGap", "openTypeOS2TypoLineGap"),
        ("hheaAscender", "openTypeHheaAscender"),
        ("hheaDescender", "openTypeHheaDescender"),
        ("hheaLineGap", "openTypeHheaLineGap"),
        ("winAscent", "openTypeOS2WinAscent"),
        ("winDescent", "openTypeOS2WinDescent"),
    ] {
        if let Some(value) = parameter(source).and_then(|parameter| parameter.value.as_i64()) {
            let value = projected_metric(source, value);
            body.push_str(&format!(
                "  <key>{target}</key><integer>{value}</integer>\n"
            ));
        }
    }
    if let Some(value) = parameter("vendorID").and_then(|parameter| parameter.value.as_str()) {
        body.push_str(&format!(
            "  <key>openTypeOS2VendorID</key><string>{}</string>\n",
            xml_escape(value),
        ));
    }
    if let Some(values) = parameter("panose").and_then(|p| projected_panose(&p.value)) {
        body.push_str("  <key>openTypeOS2Panose</key><array>");
        for value in values {
            body.push_str(&format!("<integer>{value}</integer>"));
        }
        body.push_str("</array>\n");
    }
    if let Some(param) = parameter("isFixedPitch") {
        let flag = parameter_flag(&param.value);
        body.push_str(&format!("  <key>postscriptIsFixedPitch</key><{flag}/>\n"));
    }
    if parameter("Use Typo Metrics").is_some_and(|parameter| parameter_flag(&parameter.value)) {
        body.push_str("  <key>openTypeOS2Selection</key><array><integer>7</integer></array>\n");
    }
    if let Some(parameter) = parameter("fsType") {
        let bits = embedding_bits(&parameter.value);
        body.push_str("  <key>openTypeOS2Type</key><array>");
        for bit in bits {
            body.push_str(&format!("<integer>{bit}</integer>"));
        }
        body.push_str("</array>\n");
    }
    body.push_str("</dict>");
    plist_doc(&body)
}

// Some Glyphs sources encode winDescent as a signed coordinate. UFO stores a magnitude.
// Use the same projection for write-back comparisons to preserve an unchanged native sign.
pub(super) fn projected_metric(name: &str, value: i64) -> i64 {
    if name == "winDescent" {
        value.saturating_abs()
    } else {
        value
    }
}

pub(super) fn projected_panose(value: &glyphslib::Plist) -> Option<[u32; 10]> {
    let entries = value.as_array()?;
    let mut result = [0; 10];
    if entries.len() != result.len() {
        return None;
    }
    for (slot, entry) in result.iter_mut().zip(entries) {
        *slot = u32::from(u8::try_from(entry.as_i64()?).ok()?);
    }
    Some(result)
}

pub(super) fn parameter_flag(value: &glyphslib::Plist) -> bool {
    value.as_i64().is_some_and(|value| value != 0)
        || value
            .as_str()
            .is_some_and(|value| value.eq_ignore_ascii_case("true"))
}

pub(super) fn embedding_bits(value: &glyphslib::Plist) -> Vec<i64> {
    if let Some(values) = value.as_array() {
        values
            .iter()
            .filter_map(glyphslib::Plist::as_i64)
            .filter(|bit| (0..=15).contains(bit))
            .collect()
    } else if let Some(mask) = value.as_i64() {
        (0..16).filter(|bit| mask & (1 << bit) != 0).collect()
    } else {
        Vec::new()
    }
}

/// Whether `layer` is a plain backup layer of `master`: a named layer associated with the
/// master that is not its master layer and has no special role. Brace layers (`{…}`), bracket
/// layers (`[…]`) and layers with attributes, such as color layers, are not backup layers.
pub(crate) fn is_backup_layer(layer: &Layer, master: &str) -> bool {
    layer.associated_master_id.as_deref() == Some(master)
        && layer.layer_id != master
        && layer.attr.is_empty()
        && layer.part_selection.is_empty()
        && layer.name.as_deref().is_some_and(|name| {
            let name = name.trim();
            !name.is_empty() && !name.starts_with(['{', '[', ']'])
        })
}

pub(crate) const PROJECTED_LAYER_PREFIX: &str = "com.runebender.glyphs.layer.";

fn master_layer<'a>(glyph: &'a Glyph, master: &str) -> Option<&'a Layer> {
    glyph
        .layers
        .iter()
        .find(|layer| layer.layer_id == master && layer.associated_master_id.is_none())
        .or_else(|| glyph.layers.iter().find(|layer| layer.layer_id == master))
}

/// Match the name of an imported sparse or smart-pole UFO layer to its Glyphs source.
pub(crate) fn projected_layer(
    font: &Glyphs3,
    master: &Master,
    layer: &Layer,
) -> Option<(String, Option<Vec<f32>>)> {
    if layer.associated_master_id.as_deref() != Some(master.id.as_str())
        || layer.layer_id == master.id
    {
        return None;
    }
    if let Some(location) = brace_location(font, master, layer) {
        let suffix = location
            .iter()
            .map(|value| fmt_f32(*value))
            .collect::<Vec<_>>()
            .join(",");
        return Some((
            format!("{PROJECTED_LAYER_PREFIX}brace.{suffix}"),
            Some(location),
        ));
    }
    if !layer.part_selection.is_empty() {
        return Some((
            format!("{PROJECTED_LAYER_PREFIX}smart.{}", layer.layer_id),
            None,
        ));
    }
    None
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "Glyphs coordinates use single precision"
)]
fn design_coordinate(value: f64) -> Option<f32> {
    let value = value as f32;
    value.is_finite().then_some(value)
}

fn brace_location(font: &Glyphs3, master: &Master, layer: &Layer) -> Option<Vec<f32>> {
    let mut location = if let Some(coordinates) = layer.attr.get("coordinates") {
        coordinates
            .as_array()?
            .iter()
            .map(|value| design_coordinate(value.as_f64()?))
            .collect::<Option<Vec<_>>>()?
    } else {
        let name = layer.name.as_deref()?.trim();
        name.strip_prefix('{')?
            .split_once('}')?
            .0
            .split(',')
            .map(|value| {
                value
                    .trim()
                    .parse::<f32>()
                    .ok()
                    .filter(|value| value.is_finite())
            })
            .collect::<Option<Vec<_>>>()?
    };
    if location.is_empty() || location.len() > font.axes.len() {
        return None;
    }
    for index in location.len()..font.axes.len() {
        location.push(master.axes_values.get(index).copied().unwrap_or_default());
    }
    Some(location)
}

pub(super) type AxisBounds = (Option<f32>, Option<f32>);

fn bracket_bounds(font: &Glyphs3, layer: &Layer) -> Option<Vec<AxisBounds>> {
    let rules = if let Some(rules) = layer.attr.get("axisRules") {
        rules
            .as_array()?
            .iter()
            .map(|rule| {
                let fields = rule.as_dict()?;
                let bound = |key| match fields.get(key) {
                    None => Some(None),
                    Some(value) => design_coordinate(value.as_f64()?).map(Some),
                };
                let (min, max) = (bound("min")?, bound("max")?);
                if matches!((min, max), (Some(min), Some(max)) if min > max) {
                    return None;
                }
                Some((min, max))
            })
            .collect::<Option<Vec<_>>>()?
    } else {
        let name = layer.name.as_deref()?.trim();
        let (before, value) = if let Some(value) = name.strip_prefix(']') {
            (true, value)
        } else {
            (false, name.strip_prefix('[')?)
        };
        let value = value
            .split_once(']')?
            .0
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|value| value.is_finite())?;
        vec![if before {
            (None, Some(value))
        } else {
            (Some(value), None)
        }]
    };
    (rules.len() <= font.axes.len()
        && rules
            .iter()
            .any(|(min, max)| min.is_some() || max.is_some()))
    .then_some(rules)
}

/// A bracket alternate with sparse Glyphs overrides and a full UFO interpolation set.
pub(crate) struct BracketAlternate<'a> {
    pub(crate) glyph: &'a Glyph,
    pub(crate) name: String,
    pub(crate) layers: BTreeMap<&'a str, &'a Layer>,
    pub(super) bounds: Vec<AxisBounds>,
}

pub(crate) fn bracket_alternates(font: &Glyphs3) -> Vec<BracketAlternate<'_>> {
    let mut names: HashSet<_> = font
        .glyphs
        .iter()
        .map(|glyph| glyph.name.to_ascii_lowercase())
        .collect();
    let mut alternates: Vec<BracketAlternate<'_>> = Vec::new();
    // A non-exporting base cannot participate in a compiled substitution.
    // Keep its native conditional layers untouched instead of synthesizing a rule.
    for glyph in font.glyphs.iter().filter(|glyph| glyph.export) {
        let first = alternates.len();
        let mut suffix = 1;
        for layer in &glyph.layers {
            let Some(master) = layer.associated_master_id.as_deref().filter(|id| {
                *id != layer.layer_id && font.masters.iter().any(|master| master.id == *id)
            }) else {
                continue;
            };
            let Some(bounds) = bracket_bounds(font, layer) else {
                continue;
            };
            if let Some(alternate) = alternates[first..]
                .iter_mut()
                .find(|alternate| alternate.bounds == bounds)
            {
                alternate.layers.entry(master).or_insert(layer);
                continue;
            }
            let name = loop {
                let name = format!("{}.BRACKET.{suffix}", glyph.name);
                suffix += 1;
                if names.insert(name.to_ascii_lowercase()) {
                    break name;
                }
            };
            alternates.push(BracketAlternate {
                glyph,
                name,
                layers: BTreeMap::from([(master, layer)]),
                bounds,
            });
        }
    }
    alternates
}

fn layer_to_glif(font: &Glyphs3, glyph: &Glyph, layer: &Layer) -> Result<String, String> {
    let out = layer_to_norad(font, glyph, layer)?;
    encode_glif(&out)
}

fn encode_glif(out: &norad::Glyph) -> Result<String, String> {
    let bytes = out.encode_xml().map_err(|e| format!("encode .glif: {e}"))?;
    String::from_utf8(bytes).map_err(|e| format!("glif not utf-8: {e}"))
}

/// Whether a Glyphs background layer carries drawable content worth projecting to UFO.
pub(crate) fn has_background_content(background: &Layer) -> bool {
    !background.shapes.is_empty() || !background.anchors.is_empty() || background.width != 0.0
}

/// A Glyphs master background layer as the UFO `public.background` glyph.
pub(crate) fn background_layer_to_norad(
    font: &Glyphs3,
    glyph: &Glyph,
    background: &Layer,
) -> Result<norad::Glyph, String> {
    let mut out = layer_to_norad(font, glyph, background)?;
    out.codepoints = norad::Codepoints::default();
    Ok(out)
}

/// A Glyphs layer as the UFO glyph the import writes for it.
pub(crate) fn layer_to_norad(
    font: &Glyphs3,
    glyph: &Glyph,
    layer: &Layer,
) -> Result<norad::Glyph, String> {
    layer_to_norad_named(font, glyph, layer, &glyph.name)
}

fn layer_to_norad_named(
    font: &Glyphs3,
    glyph: &Glyph,
    layer: &Layer,
    name: &str,
) -> Result<norad::Glyph, String> {
    norad::Name::new(name).map_err(|error| format!("glyph name: {error}"))?;
    let mut out = norad::Glyph::new(name);
    out.width = layer.width as f64;
    out.height = layer.vert_width.map_or(0.0, f64::from);
    out.codepoints = glyph
        .unicode
        .iter()
        .filter_map(|cp| char::from_u32(*cp))
        .collect();

    for anchor in &layer.anchors {
        out.anchors.push(norad::Anchor::new(
            anchor.pos.0 as f64,
            anchor.pos.1 as f64,
            Some(
                norad::Name::new(&anchor.name)
                    .map_err(|e| format!("anchor name {:?}: {e}", anchor.name))?,
            ),
            None,
            None,
        ));
    }

    let mut smart_values = SmartComponentValues::default();
    let mut path_closed = Vec::new();
    for shape in &layer.shapes {
        match shape {
            Shape::Image(_) | Shape::ShapeGroup(_) => continue,
            Shape::Path(path) => {
                let mut points = Vec::new();
                let mut nodes: Vec<&glyphslib::glyphs3::Node> = path.nodes.iter().collect();
                if nodes.is_empty() {
                    continue;
                }
                path_closed.push(path.closed);
                if path.closed {
                    // Glyphs stores a closed contour's start node at the
                    // END of the node list; UFO wants it first.
                    nodes.rotate_right(1);
                } else {
                    let first = nodes.remove(0);
                    points.push(norad::ContourPoint::new(
                        first.x as f64,
                        first.y as f64,
                        norad::PointType::Move,
                        is_smooth(first.node_type),
                        None,
                        None,
                    ));
                }
                for node in nodes {
                    points.push(norad::ContourPoint::new(
                        node.x as f64,
                        node.y as f64,
                        point_type(node.node_type)?,
                        is_smooth(node.node_type),
                        None,
                        None,
                    ));
                }
                let mut contour = norad::Contour::new(points, None);
                super::glyphs_export::identify_path(
                    path,
                    out.contours.len(),
                    !layer.hints.is_empty(),
                    &mut contour,
                )?;
                out.contours.push(contour);
            }
            Shape::Component(component) => {
                let ordinal = out.components.len();
                if !component.smart_component_location.is_empty() {
                    smart_values.insert_component(ordinal);
                    let values = smart_values
                        .get_mut(ordinal)
                        .expect("just inserted this component");
                    for (axis, value) in &component.smart_component_location {
                        values
                            .set_value(axis, f64::from(*value))
                            .map_err(|error| error.to_string())?;
                    }
                }
                // glyphsLib composition order: translate, rotate, scale,
                // then slant. Most sources only use position and scale.
                let mut affine = kurbo::Affine::translate((
                    component.position.0 as f64,
                    component.position.1 as f64,
                ));
                if component.angle != 0.0 {
                    affine *= kurbo::Affine::rotate((component.angle as f64).to_radians());
                }
                affine *= kurbo::Affine::scale_non_uniform(
                    component.scale.0 as f64,
                    component.scale.1 as f64,
                );
                if component.slant.0 != 0.0 || component.slant.1 != 0.0 {
                    affine *= kurbo::Affine::skew(
                        (component.slant.0 as f64).to_radians().tan(),
                        (component.slant.1 as f64).to_radians().tan(),
                    );
                }
                let c = affine.as_coeffs();
                if !font
                    .glyphs
                    .iter()
                    .any(|g| g.name == component.component_glyph)
                {
                    return Err(format!(
                        "component references missing glyph {:?}",
                        component.component_glyph
                    ));
                }
                out.components.push(norad::Component::new(
                    norad::Name::new(&component.component_glyph)
                        .map_err(|e| format!("component name: {e}"))?,
                    norad::AffineTransform {
                        x_scale: c[0],
                        xy_scale: c[1],
                        yx_scale: c[2],
                        y_scale: c[3],
                        x_offset: c[4],
                        y_offset: c[5],
                    },
                    None,
                ));
            }
        }
    }

    if !glyph.smart_component_settings.is_empty() {
        let axes = glyph
            .smart_component_settings
            .iter()
            .map(|axis| {
                let dictionary = plist::Dictionary::from_iter([
                    ("name", plist::Value::String(axis.name.clone())),
                    (
                        "bottomValue",
                        plist::Value::Integer(i64::from(axis.bottom_value).into()),
                    ),
                    (
                        "topValue",
                        plist::Value::Integer(i64::from(axis.top_value).into()),
                    ),
                ]);
                plist::Value::Dictionary(dictionary)
            })
            .collect();
        SmartComponentAxes::from_plist(&plist::Value::Array(axes))
            .map_err(|error| error.to_string())?
            .write_to_lib(&mut out.lib);
    }
    if !layer.part_selection.is_empty() {
        let pole = layer
            .part_selection
            .iter()
            .map(|(axis, selection)| {
                (
                    axis.clone(),
                    plist::Value::Integer(i64::from(*selection).into()),
                )
            })
            .collect();
        SmartComponentPole::from_plist(&plist::Value::Dictionary(pole))
            .map_err(|error| error.to_string())?
            .write_to_lib(&mut out.lib);
    }
    let component_order: Vec<_> = (0..out.components.len()).collect();
    if component_order
        .iter()
        .any(|ordinal| smart_values.get(*ordinal).is_some())
    {
        smart_values
            .write_to_lib(&mut out.lib, &component_order)
            .map_err(|error| error.to_string())?;
    }
    import_corner_hints(layer, &path_closed, &mut out);
    for (lib_key, value) in [
        (
            crate::font::model::glyph_metadata::LEFT_METRICS_KEY,
            layer
                .metric_left
                .as_deref()
                .or(glyph.metric_left.as_deref()),
        ),
        (
            crate::font::model::glyph_metadata::RIGHT_METRICS_KEY,
            layer
                .metric_right
                .as_deref()
                .or(glyph.metric_right.as_deref()),
        ),
        (
            crate::font::model::glyph_metadata::WIDTH_METRICS_KEY,
            layer
                .metric_width
                .as_deref()
                .or(glyph.metric_width.as_deref()),
        ),
    ] {
        if let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) {
            out.lib
                .insert(lib_key.into(), plist::Value::String(value.to_owned()));
        }
    }

    Ok(out)
}

/// Mirror Glyphs `Corner` and `Cap` hints into `com.runebender.cornerComponents` so imported
/// `.glyphs` serif and display fonts render and edit their live corner/cap attachments.
fn import_corner_hints(layer: &Layer, path_closed: &[bool], out: &mut norad::Glyph) {
    use crate::font::model::corner_components::{
        CornerAlignment, CornerComponent, CornerComponentKind,
    };

    if layer.hints.is_empty() {
        return;
    }
    let mut corners = Vec::new();
    for hint in &layer.hints {
        let Ok(val) = serde_json::to_value(hint) else {
            continue;
        };
        let Some(kind_str) = val
            .get("type")
            .or_else(|| val.get("hint_type"))
            .and_then(serde_json::Value::as_str)
        else {
            continue;
        };
        let kind = match kind_str {
            "Corner" => CornerComponentKind::Corner,
            "Cap" => CornerComponentKind::Cap,
            _ => continue,
        };
        let Some(name) = val
            .get("name")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|n| !n.is_empty())
        else {
            continue;
        };
        let origin = val
            .get("origin")
            .or_else(|| val.get("originNode"))
            .and_then(serde_json::Value::as_array);
        let (Some(ci), Some(raw_pi)) = (
            origin
                .and_then(|arr| arr.first())
                .and_then(serde_json::Value::as_u64)
                .map(|v| v as usize),
            origin
                .and_then(|arr| arr.get(1))
                .and_then(serde_json::Value::as_u64)
                .map(|v| v as usize),
        ) else {
            continue;
        };
        let Some(contour) = out.contours.get(ci) else {
            continue;
        };
        let n = contour.points.len();
        if n == 0 || raw_pi >= n {
            continue;
        }
        // Closed contours were rotated right by 1 during Glyphs -> UFO conversion.
        let point_index = if path_closed.get(ci).copied().unwrap_or(false) {
            (raw_pi + 1) % n
        } else {
            raw_pi
        };
        let scale_arr = val.get("scale").and_then(serde_json::Value::as_array);
        let sx = scale_arr
            .and_then(|arr| arr.first())
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(1.0);
        let sy = scale_arr
            .and_then(|arr| arr.get(1))
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(1.0);
        let alignment = match val
            .get("options")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0)
            & 3
        {
            1 => CornerAlignment::Right,
            2 => CornerAlignment::Center,
            3 => CornerAlignment::Unaligned,
            _ => CornerAlignment::Left,
        };
        corners.push(CornerComponent {
            name: name.to_owned(),
            kind,
            contour_index: ci,
            point_index,
            scale: (sx, sy),
            alignment,
        });
    }
    if !corners.is_empty() {
        CornerComponent::write_to_lib(&corners, &mut out.lib);
    }
}

fn point_type(node_type: NodeType) -> Result<norad::PointType, String> {
    Ok(match node_type {
        NodeType::Line | NodeType::LineSmooth => norad::PointType::Line,
        NodeType::Curve | NodeType::CurveSmooth => norad::PointType::Curve,
        NodeType::QCurve | NodeType::QCurveSmooth => norad::PointType::QCurve,
        NodeType::OffCurve => norad::PointType::OffCurve,
        _ => {
            return Err(format!(
                "unsupported Glyphs node type {}",
                node_type.as_str()
            ));
        }
    })
}

fn is_smooth(node_type: NodeType) -> bool {
    matches!(
        node_type,
        NodeType::LineSmooth | NodeType::CurveSmooth | NodeType::QCurveSmooth
    )
}

/// Convert a kerning class name.
///
/// Glyphs `@MMK_L_x` / `@MMK_R_x` become UFO `public.kern1.x` /
/// `public.kern2.x`. Plain names pass through.
pub(crate) fn kern_name(raw: &str, first_side: bool) -> String {
    if let Some(rest) = raw.strip_prefix("@MMK_L_") {
        return format!("public.kern1.{rest}");
    }
    if let Some(rest) = raw.strip_prefix("@MMK_R_") {
        return format!("public.kern2.{rest}");
    }
    if let Some(rest) = raw.strip_prefix('@') {
        // Bare class reference; side decides the UFO prefix.
        return if first_side {
            format!("public.kern1.{rest}")
        } else {
            format!("public.kern2.{rest}")
        };
    }
    raw.to_string()
}

/// The UFO name of one side of a right-to-left pair of Glyphs 3: `@MMK_R_x` first is
/// `public.kern1.x`, `@MMK_L_y` second is `public.kern2.y`, as glyphsLib converts them.
pub(crate) fn rtl_kern_name(raw: &str, first_side: bool) -> String {
    let (prefix, group) = if first_side {
        ("@MMK_R_", "public.kern1.")
    } else {
        ("@MMK_L_", "public.kern2.")
    };
    match raw.strip_prefix(prefix) {
        Some(rest) => format!("{group}{rest}"),
        None => raw.to_owned(),
    }
}

/// The glyphs that the right-to-left kerning of the font names, directly or through a
/// kerning group, as glyphsLib finds them.
pub(crate) fn rtl_kerning_glyphs(font: &Glyphs3) -> HashSet<String> {
    let mut glyphs = HashSet::new();
    // A first side `@MMK_R_x` names the glyphs whose left group is x, a second side `@MMK_L_y`
    // the glyphs whose right group is y.
    let mut left_groups = HashSet::new();
    let mut right_groups = HashSet::new();
    for table in font.kerning_rtl.values() {
        for (first, pairs) in table {
            match first.strip_prefix("@MMK_R_") {
                Some(group) => left_groups.insert(group),
                None => glyphs.insert(first.clone()),
            };
            for second in pairs.keys() {
                match second.strip_prefix("@MMK_L_") {
                    Some(group) => right_groups.insert(group),
                    None => glyphs.insert(second.clone()),
                };
            }
        }
    }
    for glyph in &font.glyphs {
        if glyph
            .kern_left
            .as_deref()
            .is_some_and(|group| left_groups.contains(group))
            || glyph
                .kern_right
                .as_deref()
                .is_some_and(|group| right_groups.contains(group))
        {
            glyphs.insert(glyph.name.clone());
        }
    }
    glyphs
}

/// The UFO kerning of one master: the left-to-right pairs and the right-to-left pairs in one
/// table in logical order, the right-to-left value winning.
/// `None` when the master has neither.
pub(crate) fn ufo_kerning(
    font: &Glyphs3,
    master: &str,
) -> Option<BTreeMap<String, BTreeMap<String, f32>>> {
    let ltr = font.kerning.get(master);
    let rtl = font.kerning_rtl.get(master);
    if ltr.is_none() && rtl.is_none() {
        return None;
    }
    let mut kerning: BTreeMap<String, BTreeMap<String, f32>> = BTreeMap::new();
    for (first, pairs) in ltr.into_iter().flatten() {
        let row = kerning.entry(kern_name(first, true)).or_default();
        for (second, value) in pairs {
            row.insert(kern_name(second, false), *value);
        }
    }
    for (first, pairs) in rtl.into_iter().flatten() {
        let row = kerning.entry(rtl_kern_name(first, true)).or_default();
        for (second, value) in pairs {
            row.insert(rtl_kern_name(second, false), *value);
        }
    }
    Some(kerning)
}

fn groups_plist(font: &Glyphs3) -> String {
    let rtl = rtl_kerning_glyphs(font);
    let mut groups: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for glyph in &font.glyphs {
        // A glyph's RIGHT group forms the FIRST member of kern pairs
        // (public.kern1), its LEFT group the second — same as glyphsLib.
        // A right-to-left glyph is the other way round.
        let (first, second) = if rtl.contains(&glyph.name) {
            (&glyph.kern_left, &glyph.kern_right)
        } else {
            (&glyph.kern_right, &glyph.kern_left)
        };
        if let Some(group) = first {
            groups
                .entry(format!("public.kern1.{group}"))
                .or_default()
                .push(&glyph.name);
        }
        if let Some(group) = second {
            groups
                .entry(format!("public.kern2.{group}"))
                .or_default()
                .push(&glyph.name);
        }
    }
    let mut body = String::from("<dict>\n");
    for (group, members) in groups {
        body.push_str(&format!("  <key>{}</key>\n  <array>\n", xml_escape(&group)));
        for member in members {
            body.push_str(&format!("    <string>{}</string>\n", xml_escape(member)));
        }
        body.push_str("  </array>\n");
    }
    body.push_str("</dict>");
    plist_doc(&body)
}

/// The kerning plist of one master, from UFO names.
fn kerning_plist(kerning: &BTreeMap<String, BTreeMap<String, f32>>) -> String {
    let mut body = String::from("<dict>\n");
    for (first, pairs) in kerning {
        body.push_str(&format!("  <key>{}</key>\n  <dict>\n", xml_escape(first)));
        for (second, value) in pairs {
            body.push_str(&format!(
                "    <key>{}</key>\n    <real>{}</real>\n",
                xml_escape(second),
                fmt_f32(*value)
            ));
        }
        body.push_str("  </dict>\n");
    }
    body.push_str("</dict>");
    plist_doc(&body)
}

fn axis_parameter_values<'a>(
    parameters: &'a [CustomParameter],
    name: &'a str,
    axis: &'a str,
) -> impl Iterator<Item = f32> + 'a {
    parameters
        .iter()
        .filter(move |param| !param.disabled && param.name == name)
        .filter_map(|param| param.value.as_array())
        .flatten()
        .filter_map(move |value| {
            let fields = value.as_dict()?;
            if fields.get("Axis")?.as_str()? != axis {
                return None;
            }
            let value = fields.get("Location")?;
            design_coordinate(value.as_f64().or_else(|| value.as_str()?.parse().ok())?)
        })
}

// Glyphs stores legacy instance locations as OS/2 classes.
// Weight is already in user units, but width is an index into the registered percentages.
fn instance_class(instance: &glyphslib::glyphs3::Instance, tag: &str) -> Option<f32> {
    let parameter = |name: &str| {
        instance
            .custom_parameters
            .iter()
            .find(|p| !p.disabled && p.name == name)
            .and_then(|p| p.value.as_i64().or_else(|| p.value.as_str()?.parse().ok()))
            .and_then(|value| i32::try_from(value).ok())
    };
    match tag {
        "wght" => {
            let weight = parameter("weightClass")
                .or(instance.weight_class)
                .unwrap_or(400);
            (1..=1000).contains(&weight).then_some(weight as f32)
        }
        "wdth" => {
            const PERCENT: [f32; 9] = [50., 62.5, 75., 87.5, 100., 112.5, 125., 150., 200.];
            let class = parameter("widthClass")
                .or(instance.width_class)
                .unwrap_or(5);
            PERCENT
                .get(usize::try_from(class).ok()?.checked_sub(1)?)
                .copied()
        }
        _ => None,
    }
}

pub(super) fn axis_mapping(font: &Glyphs3, index: usize) -> Vec<(f32, f32)> {
    let axis = &font.axes[index];
    if let Some(dict) = font
        .custom_parameters
        .iter()
        .find(|param| !param.disabled && param.name == "Axis Mappings")
        .and_then(|param| param.value.as_dict())
        .and_then(|axes| axes.get(axis.tag.as_str()))
        .and_then(glyphslib::Plist::as_dict)
        && let Some(mut pairs) = dict
            .iter()
            .map(|(key, value)| {
                Some((
                    key.parse::<f32>().ok()?,
                    design_coordinate(value.as_f64()?)?,
                ))
            })
            .collect::<Option<Vec<_>>>()
    {
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        if pairs.iter().all(|(user, _)| user.is_finite())
            && pairs.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 < w[1].1)
        {
            return pairs;
        }
    }
    // As in glyphsLib and fontc, use complete master locations when present.
    // Adding identity points at every master would conflict with nonidentity
    // mappings derived from instances at those same design coordinates.
    let master_locations = font.masters.iter().all(|m| {
        m.custom_parameters
            .iter()
            .any(|p| !p.disabled && p.name == "Axis Location")
    });
    let mut pairs = Vec::new();
    if master_locations {
        for master in &font.masters {
            if let Some(&design) = master.axes_values.get(index)
                && let Some(user) =
                    axis_parameter_values(&master.custom_parameters, "Axis Location", &axis.name)
                        .next()
            {
                pairs.push((user, design));
            }
        }
    }
    for (_, instance) in named_instances(font) {
        let Some(&design) = instance.axes_values.get(index) else {
            continue;
        };
        let explicit =
            axis_parameter_values(&instance.custom_parameters, "Axis Location", &axis.name).next();
        let user = if master_locations {
            explicit
        } else {
            explicit.or_else(|| instance_class(instance, &axis.tag))
        };
        if let Some(user) = user {
            pairs.push((user, design));
        }
    }
    pairs.sort_by(|left, right| {
        left.1
            .total_cmp(&right.1)
            .then_with(|| left.0.total_cmp(&right.0))
    });
    pairs.dedup();
    if pairs.len() < 2
        || pairs.iter().all(|(user, design)| user == design)
        || pairs
            .windows(2)
            .any(|pair| pair[0].0 >= pair[1].0 || pair[0].1 >= pair[1].1)
    {
        return Vec::new();
    }
    pairs
}

fn user_coordinate(design: f32, mapping: &[(f32, f32)]) -> f32 {
    for pair in mapping.windows(2) {
        let ((low_user, low_design), (high_user, high_design)) = (pair[0], pair[1]);
        if (low_design..=high_design).contains(&design) {
            return low_user
                + (high_user - low_user) * (design - low_design) / (high_design - low_design);
        }
    }
    let endpoint = if mapping.first().is_some_and(|(_, start)| design < *start) {
        mapping.first()
    } else {
        mapping.last()
    };
    endpoint.map_or(design, |(user, matched)| user + (design - matched))
}

fn write_location(xml: &mut String, font: &Glyphs3, values: &[f32]) {
    use std::fmt::Write as _;
    for (index, axis) in font.axes.iter().enumerate() {
        let value = values.get(index).copied().unwrap_or_default();
        writeln!(
            xml,
            "        <dimension name=\"{}\" xvalue=\"{}\"/>",
            xml_escape(&axis.name),
            fmt_f32(value)
        )
        .expect("writing to a String succeeds");
    }
}

pub(super) const INSTANCE_RECORDS: &str = "com.runebender.glyphs.instanceRecords";
pub(super) const INSTANCE_SLOT: &str = "com.runebender.glyphs.instanceSlot";

pub(super) fn projected_instance(instance: &glyphslib::glyphs3::Instance) -> bool {
    instance.exports
        && matches!(
            instance.export_type,
            glyphslib::glyphs3::ExportType::Static | glyphslib::glyphs3::ExportType::Single
        )
}

fn named_instances(font: &Glyphs3) -> impl Iterator<Item = (usize, &glyphslib::glyphs3::Instance)> {
    font.instances
        .iter()
        .enumerate()
        .filter(|(_, instance)| projected_instance(instance))
}

fn origin_master(font: &Glyphs3) -> &Master {
    if let Some(master) = font
        .custom_parameters
        .iter()
        .find(|p| {
            !p.disabled && (p.name == "Variable Font Origin" || p.name == "Variation Font Origin")
        })
        .and_then(|p| p.value.as_str())
        .and_then(|id| font.masters.iter().find(|m| m.id == id))
    {
        return master;
    }
    // Match fontc's base style selection, including families with a common
    // style modifier (for example, "Text Light", "Text" and "Text Bold").
    fn words(master: &Master) -> impl Iterator<Item = &str> {
        let name = master.name.trim();
        if name.is_empty() { "Regular" } else { name }.split_whitespace()
    }
    let mut common: Vec<_> = words(&font.masters[0]).collect();
    for master in &font.masters[1..] {
        common.retain(|word| words(master).any(|w| w == *word));
    }
    font.masters
        .iter()
        .find(|m| words(m).eq(common.iter().copied()))
        .or_else(|| {
            font.masters.iter().find(|m| {
                words(m)
                    .filter(|w| *w != "Regular")
                    .eq(common.iter().copied())
            })
        })
        .unwrap_or(&font.masters[0])
}

pub(super) fn axis_limits(
    font: &Glyphs3,
    i: usize,
    sparse: impl Iterator<Item = f32>,
    mapping: &[(f32, f32)],
) -> (f32, f32, f32) {
    let default_master = origin_master(font);
    let axis = &font.axes[i];
    let values = font
        .masters
        .iter()
        .map(|m| m.axes_values.get(i).copied().unwrap_or_default())
        .chain(sparse)
        .chain(axis_parameter_values(
            &font.custom_parameters,
            "Virtual Master",
            &axis.name,
        ));
    let (min, max) = values.fold((f32::INFINITY, f32::NEG_INFINITY), |(min, max), value| {
        (min.min(value), max.max(value))
    });
    let default = default_master.axes_values.get(i).copied().unwrap_or(min);
    (
        user_coordinate(min, mapping),
        user_coordinate(default, mapping),
        user_coordinate(max, mapping),
    )
}

fn designspace_xml(
    font: &Glyphs3,
    family: &str,
    brace_sources: &BTreeMap<(String, String), Vec<f32>>,
    brackets: &[BracketAlternate<'_>],
) -> String {
    use std::fmt::Write as _;
    let mut xml = String::from(
        "<?xml version='1.0' encoding='UTF-8'?>\n<designspace format=\"4.1\">\n  <axes>\n",
    );
    for (i, axis) in font.axes.iter().enumerate() {
        let mapping = axis_mapping(font, i);
        let (min, default, max) = axis_limits(
            font,
            i,
            brace_sources
                .values()
                .filter_map(|values| values.get(i).copied()),
            &mapping,
        );
        writeln!(xml,
            "    <axis tag=\"{}\" name=\"{}\" minimum=\"{}\" maximum=\"{}\" default=\"{}\" hidden=\"{}\">",
            xml_escape(&axis.tag),
            xml_escape(&axis.name),
            fmt_f32(min),
            fmt_f32(max),
            fmt_f32(default),
            if axis.hidden { 1 } else { 0 },
        ).expect("writing to a String succeeds");
        for (user, design) in mapping {
            writeln!(
                xml,
                "      <map input=\"{}\" output=\"{}\"/>",
                fmt_f32(user),
                fmt_f32(design)
            )
            .expect("writing to a String succeeds");
        }
        xml.push_str("    </axis>\n");
    }
    xml.push_str("  </axes>\n");
    if !brackets.is_empty() {
        xml.push_str("  <rules>\n");
        for bracket in brackets {
            writeln!(
                xml,
                "    <rule name=\"{}\"><conditionset>",
                xml_escape(&bracket.name)
            )
            .expect("writing to a String succeeds");
            for (axis, (min, max)) in font.axes.iter().zip(&bracket.bounds) {
                if min.is_none() && max.is_none() {
                    continue;
                }
                write!(xml, "      <condition name=\"{}\"", xml_escape(&axis.name))
                    .expect("writing to a String succeeds");
                if let Some(min) = min {
                    write!(xml, " minimum=\"{}\"", fmt_f32(*min))
                        .expect("writing to a String succeeds");
                }
                if let Some(max) = max {
                    write!(xml, " maximum=\"{}\"", fmt_f32(*max))
                        .expect("writing to a String succeeds");
                }
                xml.push_str("/>\n");
            }
            writeln!(
                xml,
                "    </conditionset><sub name=\"{}\" with=\"{}\"/></rule>",
                xml_escape(&bracket.glyph.name),
                xml_escape(&bracket.name)
            )
            .expect("writing to a String succeeds");
        }
        xml.push_str("  </rules>\n");
    }
    xml.push_str("  <sources>\n");
    for master in &font.masters {
        let master_name = master_display_name(font, master);
        xml.push_str(&format!(
            "    <source filename=\"{}\" familyname=\"{}\" stylename=\"{}\">\n      <location>\n",
            xml_escape(&master_ufo_name(font, master)),
            xml_escape(family),
            xml_escape(&master_name)
        ));
        write_location(&mut xml, font, &master.axes_values);
        xml.push_str("      </location>\n    </source>\n");
        for ((_, name), location) in brace_sources.iter().filter(|((id, _), _)| id == &master.id) {
            writeln!(
                xml,
                "    <source filename=\"{}\" layer=\"{}\"><location>",
                xml_escape(&master_ufo_name(font, master)),
                xml_escape(name)
            )
            .expect("writing to a String succeeds");
            write_location(&mut xml, font, location);
            xml.push_str("    </location></source>\n");
        }
    }
    xml.push_str("  </sources>\n");
    let mut instances = named_instances(font).peekable();
    if instances.peek().is_some() {
        xml.push_str("  <instances>\n");
        for (slot, instance) in instances {
            xml.push_str(&format!(
                "    <instance name=\"{}\" familyname=\"{}\" stylename=\"{}\"><location>\n",
                xml_escape(&instance.name),
                xml_escape(family),
                xml_escape(&instance.name)
            ));
            write_location(&mut xml, font, &instance.axes_values);
            write!(
                xml,
                "    </location><lib><dict><key>{INSTANCE_SLOT}</key><integer>{slot}</integer>"
            )
            .expect("writing to a String succeeds");
            if instance.is_bold {
                write!(
                    xml,
                    "<key>{}</key><true/>",
                    crate::font::compiler::stat::INSTANCE_IS_BOLD_KEY
                )
                .expect("writing to a String succeeds");
            }
            if instance.is_italic {
                write!(
                    xml,
                    "<key>{}</key><true/>",
                    crate::font::compiler::stat::INSTANCE_IS_ITALIC_KEY
                )
                .expect("writing to a String succeeds");
            }
            let write_tag_list = |xml: &mut String, param_name: &str, key: &str| {
                let tags: Vec<&str> = instance
                    .custom_parameters
                    .iter()
                    .filter(|p| !p.disabled && p.name == param_name)
                    .filter_map(|p| p.value.as_str())
                    .collect();
                if !tags.is_empty() {
                    write!(xml, "<key>{key}</key><array>").expect("writing to a String succeeds");
                    for tag in tags {
                        write!(xml, "<string>{}</string>", xml_escape(tag))
                            .expect("writing to a String succeeds");
                    }
                    xml.push_str("</array>");
                }
            };
            write_tag_list(
                &mut xml,
                "Elidable STAT Axis Value Name",
                crate::font::compiler::stat::INSTANCE_ELIDABLE_AXES_KEY,
            );
            write_tag_list(
                &mut xml,
                "Style Name as STAT entry",
                crate::font::compiler::stat::INSTANCE_MANUAL_AXES_KEY,
            );
            writeln!(xml, "</dict></lib></instance>").expect("writing to a String succeeds");
        }
        xml.push_str("  </instances>\n");
    }
    let variable_stat_export = variable_exports_stat(font);
    // Slots refer to the opening records even when a deletion is saved and then undone.
    // Only advertise records whose opaque native data survives this representation.
    let instance_records = serde_json::to_string(&font.instances)
        .ok()
        .filter(|snapshot| {
            serde_json::from_str::<Vec<glyphslib::glyphs3::Instance>>(snapshot)
                .is_ok_and(|decoded| decoded == font.instances)
        });
    if instance_records.is_some() || variable_stat_export {
        xml.push_str("  <lib><dict>");
        if let Some(snapshot) = instance_records {
            write!(
                xml,
                "<key>{INSTANCE_RECORDS}</key><string>{}</string>",
                xml_escape(&snapshot)
            )
            .expect("writing to a String succeeds");
        }
        if variable_stat_export {
            write!(
                xml,
                "<key>{}</key><true/>",
                crate::font::compiler::stat::VARIABLE_STAT_EXPORT_KEY
            )
            .expect("writing to a String succeeds");
        }
        xml.push_str("</dict></lib>\n");
    }
    xml.push_str("</designspace>\n");
    xml
}

fn variable_exports_stat(font: &Glyphs3) -> bool {
    let mut has_variable = false;
    let mut all_disabled = true;
    for instance in &font.instances {
        if !instance.exports || instance.export_type != glyphslib::glyphs3::ExportType::Variable {
            continue;
        }
        has_variable = true;
        let disabled = instance
            .custom_parameters
            .iter()
            .rev()
            .find(|p| !p.disabled && p.name == "Export STAT Table")
            .and_then(|p| match &p.value {
                glyphslib::Plist::Integer(v) => Some(*v == 0),
                glyphslib::Plist::String(s) => Some(s == "0" || s.eq_ignore_ascii_case("false")),
                _ => None,
            })
            .unwrap_or(false);
        if !disabled {
            all_disabled = false;
        }
    }
    has_variable && !all_disabled
}

fn plist_doc(body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n{body}\n</plist>\n"
    )
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn fmt_f32(v: f32) -> String {
    if v.fract() == 0.0 {
        fmt_f64(f64::from(v))
    } else {
        // The shortest text that reads back as the same f32. Widening first would print
        // digits that the Designspace reader rejects as not round-tripping.
        format!("{v}")
    }
}

fn fmt_f64(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", crate::outline::glyph_paths::round_units(v))
    } else {
        format!("{v}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unnamed_master_uses_only_an_unambiguous_matching_style() {
        let source = r#"{.formatVersion = 3; familyName = Test; unitsPerEm = 1000;
            axes = ({name = Weight; tag = wght;});
            fontMaster = ({id = M; axesValues = (400);});
            glyphs = (); instances = ({name = Regular; axesValues = (400);});}"#;
        let GlyphsFont::Glyphs3(mut font) = GlyphsFont::load_str(source).unwrap() else {
            panic!("expected Glyphs 3")
        };
        assert_eq!(master_display_name(&font, &font.masters[0]), "Regular");
        let mut alternate = font.instances[0].clone();
        alternate.name = "Book".into();
        font.instances.push(alternate);
        assert_eq!(master_display_name(&font, &font.masters[0]), "400");
        font.masters[0].name = "Text".into();
        assert_eq!(master_display_name(&font, &font.masters[0]), "Text");
    }

    #[test]
    fn legacy_instances_keep_design_coordinates_and_define_user_axes() {
        let source = r#"{
            familyName = Legacy; unitsPerEm = 1000;
            fontMaster = (
                {id = thin; weight = Light; weightValue = 26;},
                {id = regular; weightValue = 90;},
                {id = bold; weight = Bold; weightValue = 190; widthValue = 70;}
            );
            instances = (
                {name = Thin; interpolationWeight = 26; weightClass = Thin;},
                {name = Regular; interpolationWeight = 90;},
                {name = SemiCondensed; widthClass = SemiCondensed; interpolationWeight = 90; interpolationWidth = 89;},
                {name = Black; weightClass = Black; widthClass = "Extra Condensed";
                 interpolationWeight = 190; interpolationWidth = 70;
                 customParameters = ({name = "Axis Location"; value = ({Axis = Weight; Location = "900";});});}
            );
        }"#;
        let GlyphsFont::Glyphs3(font) = upgrade_source(GlyphsFont::load_str(source).unwrap())
        else {
            panic!("expected an upgraded document");
        };
        assert_eq!(font.masters[1].axes_values, [90., 100.]);
        assert_eq!(font.instances[3].axes_values, [190., 70.]);
        let weight = axis_mapping(&font, 0);
        assert_eq!(weight, [(100., 26.), (400., 90.), (900., 190.)]);
        assert_eq!(
            axis_limits(&font, 0, std::iter::empty(), &weight),
            (100., 400., 900.)
        );
        assert_eq!(
            axis_mapping(&font, 1),
            [(62.5, 70.), (87.5, 89.), (100., 100.)]
        );
    }

    #[test]
    fn explicit_origin_and_map_override_base_style_and_classes() {
        let source = r#"{
            .formatVersion = 3; familyName = Text; unitsPerEm = 1000;
            axes = ({name = Weight; tag = wght;});
            fontMaster = (
                {id = thin; name = "Text Thin"; axesValues = (10);},
                {id = regular; name = "Text Regular"; axesValues = (40);},
                {id = bold; name = "Text Bold"; axesValues = (70);}
            );
            customParameters = (
                {name = "Variable Font Origin"; value = thin;},
                {name = "Axis Mappings"; value = {wght = {100 = 10; 400 = 40; 700 = 70;};};}
            );
            instances = ({name = Bold; axesValues = (70); weightClass = 800;});
        }"#;
        let GlyphsFont::Glyphs3(mut font) = GlyphsFont::load_str(source).unwrap() else {
            panic!("expected a Glyphs 3 document");
        };
        let mapping = axis_mapping(&font, 0);
        assert_eq!(
            axis_limits(&font, 0, std::iter::empty(), &mapping),
            (100., 100., 700.)
        );
        font.custom_parameters[0].disabled = true;
        assert_eq!(
            axis_limits(&font, 0, std::iter::empty(), &mapping),
            (100., 400., 700.)
        );
        font.custom_parameters.clear();
        assert!(
            axis_mapping(&font, 0).is_empty(),
            "a lone class cannot define a scale"
        );
    }

    #[test]
    fn exports_authored_metadata_and_skips_disabled_glyphs() {
        use crate::font::compiler::{CompiledFont, ExportCompileOptions};
        use crate::font::model::glyph_metadata::OpenTypeGlyphCategory;
        use crate::font::project::Project;

        let scratch = crate::helper_process::TemporaryDirectory::new("rb-glyphs-metadata").unwrap();
        let text = MINIMAL_GLYPHS3
            .replace("unitsPerEm = 1000;", "unitsPerEm = 1000; versionMajor = 2; versionMinor = 17;")
            .replace("glyphname = A;", "glyphname = A; production = uni0041; subCategory = Ligature;")
            .replace("width = 600;", "width = 600; vertWidth = 900;")
            .replace("glyphs = (", "glyphs = ( { glyphname = _part.fixture; export = 0; layers = ({layerId = m01; width = 0;}, {layerId = m02; width = 0;}); },");
        let package = scratch.path().join("Metadata.glyphspackage");
        GlyphsFont::load_str(&text).unwrap().save(&package).unwrap();
        let project = Project::load(&package).unwrap();
        let source = project.source_id(0).unwrap();
        let layer = project.document_sources().next().unwrap().default_layer();
        assert_eq!(project.document_layer("A", &layer).unwrap().height(), 900.0);
        assert_eq!(
            project
                .document_source_glyph_metadata(source, "A")
                .unwrap()
                .category(),
            Some(&OpenTypeGlyphCategory::Ligature),
        );
        assert!(
            !project
                .document_source_glyph_metadata(source, "_part.fixture")
                .unwrap()
                .exported()
        );
        let compiled = CompiledFont::export(
            project.babelfont_snapshot().unwrap(),
            ExportCompileOptions::default(),
        )
        .unwrap();
        assert!(compiled.glyph_order.iter().any(|name| name == "uni0041"));
        assert!(
            compiled
                .glyph_order
                .iter()
                .all(|name| name != "_part.fixture")
        );

        let (mut sources, _) =
            super::super::foreign::working_document_from_project(&project).unwrap();
        let metadata =
            crate::font::model::glyph_metadata::CanonicalSourceGlyphMetadata::new(false, None);
        for source in &mut sources {
            crate::font::model::glyph_metadata::write_source_glyph_metadata_to_ufo(
                &mut source.font,
                [("A", &metadata)],
            )
            .unwrap();
            source
                .font
                .default_layer_mut()
                .get_glyph_mut("A")
                .unwrap()
                .height = 911.0;
        }
        let stage = scratch.path().join("Updated.glyphspackage");
        super::super::glyphs_export::write_back(&package, &sources, &stage).unwrap();
        let GlyphsFont::Glyphs3(updated) = GlyphsFont::load(&stage).unwrap() else {
            panic!("expected a Glyphs 3 font");
        };
        let edited = updated
            .glyphs
            .iter()
            .find(|glyph| glyph.name == "A")
            .unwrap();
        assert!(!edited.export);
        assert_eq!(edited.production.as_deref(), Some("uni0041"));
        assert_eq!(edited.subcategory, None);
        assert!(
            edited
                .layers
                .iter()
                .all(|layer| layer.vert_width == Some(911.0))
        );
        assert_eq!(updated.version.major, 2);
        assert_eq!(updated.version.minor, 17);
    }

    #[test]
    fn disabled_glyph_does_not_create_an_unresolvable_bracket_rule() {
        let text = MINIMAL_GLYPHS3.replace("glyphname = A;", "glyphname = A; export = 0;")
            .replacen("layers = (", "layers = ({layerId = conditional; associatedMasterId = m01; attr = {axisRules = ({min = 600;});};},", 1);
        let result = open_glyphs(&text).unwrap();
        assert!(
            result
                .files
                .iter()
                .all(|file| !file.text.contains("A.BRACKET."))
        );
    }

    #[test]
    fn projects_brace_bracket_and_named_instance_records() {
        let text = MINIMAL_GLYPHS3
            .replace("glyphs = (", "instances = ({ name = Medium; axesValues = (500); });\nglyphs = (")
            .replacen("layers = (", r#"layers = (
                {layerId = intermediate; associatedMasterId = m01; attr = {coordinates = (500);};},
                {layerId = conditional; associatedMasterId = m01; attr = {axisRules = ({min = 600;});};},"#, 1);
        let result = glyphs_to_ufo_files(&text).unwrap();
        assert!(result.warnings.is_empty(), "{:?}", result.warnings);
        let document = result
            .files
            .iter()
            .find(|file| file.path.ends_with(".designspace"))
            .unwrap();
        let document = super::super::designspace::parse(&document.text).unwrap();
        assert_eq!(
            document
                .sources
                .iter()
                .filter(|source| source.layer.is_some())
                .count(),
            1
        );
        assert_eq!(document.rules.rules.len(), 1);
        assert_eq!(document.instances[0].stylename.as_deref(), Some("Medium"));
    }

    #[test]
    fn glyphs_package_projects_variations_and_preserves_original_records_on_save() {
        use crate::font::model::smart_components::{
            SMART_COMPONENT_AXES_KEY, SMART_COMPONENT_VALUES_KEY,
        };
        use crate::font::project::Project;
        use crate::font::variable::SourceId;
        use std::fs;

        let dir = std::env::temp_dir().join(format!("rb-glyphs-fidelity-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        let package = dir.join("Fidelity.glyphspackage");
        GlyphsFont::load_str(FIDELITY_GLYPHS)
            .unwrap()
            .save(&package)
            .unwrap();
        let features = package.join("features");
        fs::create_dir(&features).unwrap();
        let external = [
            ("_Languages.fea", "languagesystem DFLT dflt;\n"),
            ("@Upper.fea", "A B\n"),
            ("salt.fea", "sub A by B;\n"),
        ];
        for (name, text) in external {
            fs::write(features.join(name), text).unwrap();
        }

        let GlyphsFont::Glyphs3(before) = GlyphsFont::load(&package).unwrap() else {
            panic!("Glyphs 3 package")
        };
        let mut project = Project::load(&package).unwrap();
        let space = project.document_designspace().unwrap();
        assert_eq!(space.sources().len(), 2);
        assert_ne!(space.sources()[0].filename, space.sources()[1].filename);
        assert_eq!(space.sparse_sources().len(), 1);
        assert_eq!(space.rules().len(), 1);
        assert_eq!(space.instances().len(), 1);
        assert_eq!(space.axes()[0].design_maximum(), 900.0);
        assert_eq!(space.axes()[0].design_minimum(), 50.0);
        let features_before = project
            .document_feature_text(SourceId(0))
            .unwrap()
            .to_owned();
        assert!(features_before.contains("languagesystem DFLT dflt;"));
        assert!(features_before.contains("@Upper"));
        assert!(features_before.contains("sub A by B;"));
        let regular = project.encode_ufo_source(SourceId(0)).unwrap();
        assert_eq!(regular.font_info.open_type_os2_selection, Some(vec![7]));
        assert_eq!(regular.font_info.open_type_os2_type, Some(vec![2]));
        assert!(
            regular
                .get_glyph("A")
                .unwrap()
                .lib
                .contains_key(SMART_COMPONENT_AXES_KEY)
        );
        assert!(
            regular
                .get_glyph("B")
                .unwrap()
                .lib
                .contains_key(SMART_COMPONENT_VALUES_KEY)
        );
        project
            .compile()
            .expect("projected features and variations compile with fontc");

        let layer = project
            .document_source(SourceId(0))
            .unwrap()
            .default_layer();
        project
            .edit_document_layer("A", &layer, |draft| {
                draft.set_width(525.0)?;
                Ok(())
            })
            .unwrap();
        project.save().unwrap();
        let GlyphsFont::Glyphs3(after) = GlyphsFont::load(&package).unwrap() else {
            panic!("Glyphs 3 package")
        };
        assert_eq!(after.custom_parameters, before.custom_parameters);
        assert_eq!(after.masters, before.masters);
        assert_eq!(after.instances, before.instances);
        assert_eq!(after.classes, before.classes);
        assert_eq!(after.feature_prefixes, before.feature_prefixes);
        assert_eq!(after.features, before.features);
        assert_eq!(after.glyphs[0].layers[0].width, 525.0);
        assert_eq!(after.glyphs[0].layers[1..], before.glyphs[0].layers[1..]);
        assert_eq!(after.glyphs[1], before.glyphs[1]);
        for (name, text) in external {
            assert_eq!(fs::read_to_string(features.join(name)).unwrap(), text);
        }

        let reopened = Project::load(&package).unwrap();
        assert_eq!(
            reopened.document_feature_text(SourceId(0)),
            Some(features_before.as_str())
        );
        reopened
            .compile()
            .expect("reopened Glyphs package compiles with fontc");

        // A kerning edit regenerates fontinfo.plist but must keep the external feature files
        // as the sole source of their records.
        let (mut working, _) =
            super::super::foreign::working_document_from_project(&reopened).unwrap();
        let name = norad::Name::new("A").unwrap();
        working[0]
            .font
            .kerning
            .entry(name.clone())
            .or_default()
            .insert(name, -14.0);
        let rewritten = dir.join("Rewritten.glyphspackage");
        super::super::glyphs_export::write_back(&package, &working, &rewritten).unwrap();
        let GlyphsFont::Glyphs3(rewritten) = GlyphsFont::load(&rewritten).unwrap() else {
            panic!("Glyphs 3 package")
        };
        assert_eq!(rewritten.classes, before.classes);
        assert_eq!(rewritten.feature_prefixes, before.feature_prefixes);
        assert_eq!(rewritten.features, before.features);
        assert_eq!(rewritten.kerning["m01"]["A"]["A"], -14.0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn instance_edits_write_back_by_original_slot_and_undo_restores_native_fields() {
        use crate::font::history::HistoryDirection;
        use crate::font::project::Project;

        let scratch =
            crate::helper_process::TemporaryDirectory::new("glyphs-instance-slots").unwrap();
        let path = scratch.path().join("Instances.glyphspackage");
        let source = FIDELITY_GLYPHS.replace(
            "instances = ({name = Medium;",
            "instances = ({name = Medium; exports = 0; id = HIDDEN; axesValues = (300);}, {name = Medium; id = MEDIUM;",
        );
        GlyphsFont::load_str(&source).unwrap().save(&path).unwrap();
        let read = || {
            GlyphsFont::load(&path)
                .unwrap()
                .as_glyphs3()
                .unwrap()
                .instances
                .clone()
        };
        let original = read();
        let mut project = Project::load(&path).unwrap();
        let id = project.document_designspace().unwrap().instances()[0].id();
        assert!(project.remove_instance(id).unwrap());
        project.save().unwrap();
        assert_eq!(read(), original[..1]);
        assert!(project.undo_sources(HistoryDirection::Undo).unwrap());
        project.save().unwrap();
        assert_eq!(read(), original);

        let (sources, document) =
            super::super::foreign::working_document_from_project(&project).unwrap();
        let mut document = document.expect("multi-master Glyphs designspace");
        document.axes[0].hidden = true;
        let instance = &mut document.instances[0];
        instance.stylename = Some("Book".to_owned());
        instance.location[0].xvalue = Some(475.0);
        let stage = scratch.path().join("Edited.glyphspackage");
        super::super::glyphs_export::write_back_document(&path, &sources, Some(&document), &stage)
            .unwrap();
        let saved = GlyphsFont::load(&stage).unwrap();
        let saved = saved.as_glyphs3().unwrap();
        assert!(saved.axes[0].hidden);
        let mut expected = original;
        expected[1].name = "Book".into();
        expected[1].axes_values[0] = 475.0;
        assert_eq!(saved.instances, expected);
    }

    const FIDELITY_GLYPHS: &str = r#"{
.appVersion = "3260";
.formatVersion = 3;
familyName = Fidelity;
unitsPerEm = 1000;
axes = ({name = Weight; tag = wght;});
fontMaster = (
{id = m01; name = Regular; axesValues = (100); customParameters = ({name = "Axis Location"; value = ({Axis = Weight; Location = 400;});});},
{id = m02; name = Regular; axesValues = (700); customParameters = ({name = "Axis Location"; value = ({Axis = Weight; Location = 700;});});}
);
instances = ({name = Medium; axesValues = (400); customParameters = ({name = "Axis Location"; value = ({Axis = Weight; Location = 550;});});});
customParameters = (
{name = "Use Typo Metrics"; value = 1;},
{name = fsType; value = (2);},
{name = "Virtual Master"; value = ({Axis = Weight; Location = 900;});},
{name = "Virtual Master"; value = ({Axis = Weight; Location = 50;});},
{name = "Write DisplayStrings"; value = 1;},
{name = "Disable Last Change"; value = 1;}
);
glyphs = (
{glyphname = A; unicode = 65; partsSettings = ({name = Height; bottomValue = 0; topValue = 100;}); layers = (
{layerId = m01; width = 500; shapes = ({closed = 1; nodes = ((0,0,l),(250,600,l),(500,0,l));});},
{layerId = m02; width = 550; shapes = ({closed = 1; nodes = ((0,0,l),(275,600,l),(550,0,l));});},
{layerId = m01-brace; associatedMasterId = m01; attr = {coordinates = (400);}; width = 530; shapes = ({closed = 1; nodes = ((0,0,l),(265,600,l),(530,0,l));});},
{layerId = m02-bracket; associatedMasterId = m02; attr = {axisRules = ({min = 550;});}; width = 580; shapes = ({closed = 1; nodes = ((0,0,l),(290,600,l),(580,0,l));});}
);},
{glyphname = B; unicode = 66; layers = (
{layerId = m01; width = 520; shapes = ({ref = A; piece = {Height = 0;};});},
{layerId = m02; width = 550; shapes = ({ref = A; piece = {Height = 0;};});}
);}
);
}"#;

    #[test]
    fn package_matches_single_file() {
        let from_file = glyphs_to_ufo_files(MINIMAL_GLYPHS3).unwrap();

        let scratch = crate::helper_process::TemporaryDirectory::new("rb-glyphspackage").unwrap();
        let pkg = scratch.path().join("TestSans.glyphspackage");
        GlyphsFont::load_str(MINIMAL_GLYPHS3)
            .unwrap()
            .save(&pkg)
            .unwrap();

        let mut entries = std::collections::HashMap::new();
        for entry in walk(&pkg) {
            let rel = entry
                .strip_prefix(&pkg)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            entries.insert(rel, std::fs::read_to_string(&entry).unwrap());
        }
        assert!(entries.contains_key("fontinfo.plist"));
        assert!(entries.contains_key("order.plist"));
        assert!(entries.keys().any(|k| k.starts_with("glyphs/")));

        let from_package = glyphs_package_to_ufo_files(&entries).unwrap();

        assert_eq!(from_package.family_name, from_file.family_name);
        let mut a: Vec<&str> = from_package.files.iter().map(|f| f.path.as_str()).collect();
        let mut b: Vec<&str> = from_file.files.iter().map(|f| f.path.as_str()).collect();
        a.sort();
        b.sort();
        assert_eq!(a, b);
    }

    #[test]
    fn package_without_fontinfo_is_rejected() {
        let entries = std::collections::HashMap::new();
        let Err(err) = glyphs_package_to_ufo_files(&entries) else {
            panic!("an empty package should not convert");
        };
        assert!(err.contains("fontinfo.plist"), "{err}");
    }

    fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        let Ok(read) = std::fs::read_dir(dir) else {
            return out;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_dir() {
                out.extend(walk(&path));
            } else {
                out.push(path);
            }
        }
        out
    }

    const MINIMAL_GLYPHS3: &str = r#"{
.formatVersion = 3;
familyName = "Test Sans";
unitsPerEm = 1000;
metrics = ( { type = ascender; }, { type = descender; }, { type = "x-height"; } );
fontMaster = (
  { id = "m01"; name = Regular; axesValues = ( 400 ); metricValues = ( { pos = 800; }, { pos = -200; }, { pos = 500; } ); },
  { id = "m02"; name = Bold; axesValues = ( 700 ); metricValues = ( { pos = 810; }, { pos = -190; }, { pos = 520; } ); }
);
axes = ( { name = Weight; tag = wght; } );
glyphs = (
  {
    glyphname = A;
    unicode = 65;
    kernRight = A;
    layers = (
      { layerId = "m01"; width = 600; shapes = ( { closed = 1; nodes = ( (0,0,l), (300,700,l), (600,0,l) ); } ); anchors = ( { name = top; pos = (300,700); } ); },
      { layerId = "m02"; width = 620; shapes = ( { closed = 1; nodes = ( (0,0,l), (310,700,l), (620,0,l) ); } ); }
    );
  },
  {
    glyphname = Aacute;
    unicode = 193;
    layers = (
      { layerId = "m01"; width = 600; shapes = ( { ref = A; } ); },
      { layerId = "m02"; width = 620; shapes = ( { ref = A; } ); }
    );
  }
);
kerningLTR = { m01 = { "@MMK_L_A" = { "@MMK_R_A" = -20; }; }; };
}"#;

    #[test]
    fn glyphs_default_master_controls_nested_component_flattening() {
        use crate::analysis::google_fonts::load_source;
        use crate::font::compiler::{CompiledFont, ExportCompileOptions};
        use skrifa::raw::TableProvider as _;

        let nested = MINIMAL_GLYPHS3.replace(
            "glyphs = (",
            r#"glyphs = ({
            glyphname = Agrave;
            unicode = 192;
            layers = (
                { layerId = m01; width = 600; shapes = ( { ref = Aacute; } ); },
                { layerId = m02; width = 620; shapes = ( { ref = Aacute; } ); }
            );
        },"#,
        );
        for (master, depth) in [("Regular", 1), ("Bold", 2)] {
            let scratch = tempfile::tempdir().unwrap();
            let path = scratch.path().join("Nested.glyphs");
            let marker = format!("name = {master};");
            let text = nested.replace(&marker, &format!("{marker} userData = {{ com.github.googlei18n.ufo2ft.filters = ({{name = flattenComponents;}}); }};"));
            std::fs::write(&path, text).unwrap();
            let project = load_source(&path).unwrap();
            let compiled = CompiledFont::export(
                project.babelfont_snapshot().unwrap(),
                ExportCompileOptions::default(),
            )
            .unwrap();
            let font = skrifa::FontRef::new(&compiled.bytes).unwrap();
            assert_eq!(font.maxp().unwrap().max_component_depth(), Some(depth));
        }
    }

    #[test]
    fn glyphs_production_export_uses_glyph_data_and_authored_names() {
        use crate::analysis::google_fonts::load_source;
        use crate::font::compiler::{CompiledFont, ExportCompileOptions};
        use skrifa::MetadataProvider as _;

        let text = MINIMAL_GLYPHS3
            .replace(
                "glyphname = Aacute;",
                "glyphname = Aacute; production = AacuteCustom;",
            )
            .replace(
                "glyphs = (",
                r#"glyphs = ({
                    glyphname = uni00A0.guru;
                    unicode = 160;
                    layers = (
                        { layerId = m01; width = 260; },
                        { layerId = m02; width = 260; }
                    );
                },"#,
            );
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("Test.glyphs");
        std::fs::write(&path, &text).unwrap();
        let project = load_source(&path).unwrap();

        for (production_names, expected_names) in [
            (true, ["uni00A0", "AacuteCustom"]),
            (false, ["uni00A0.guru", "Aacute"]),
        ] {
            let compiled = CompiledFont::export(
                project.babelfont_snapshot().unwrap(),
                ExportCompileOptions {
                    production_names,
                    ..ExportCompileOptions::default()
                },
            )
            .unwrap();
            let font = skrifa::FontRef::new(&compiled.bytes).unwrap();
            for (codepoint, expected_name) in [0x00A0_u32, 0x00C1].into_iter().zip(expected_names) {
                let id = font.charmap().map(codepoint).unwrap();
                assert_eq!(compiled.glyph_order[id.to_u32() as usize], expected_name);
            }
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    fn includes_enabled_layout_code_in_each_working_master() {
        let text = MINIMAL_GLYPHS3.replace(
            "glyphs = (",
            r#"features = ({ tag = liga; code = "sub A A by Aacute;"; });
classes = ({ name = Upper; code = "A Aacute"; });
glyphs = ("#,
        );
        let result = glyphs_to_ufo_files(&text).unwrap();
        let files: Vec<_> = result
            .files
            .iter()
            .filter(|file| file.path.ends_with("/features.fea"))
            .collect();
        assert_eq!(files.len(), 2);
        assert!(
            files.iter().all(
                |file| file.text.contains("@Upper") && file.text.contains("sub A A by Aacute;")
            )
        );
        assert!(result.warnings.is_empty());
    }

    #[test]
    fn converts_minimal_glyphs3() {
        let result = glyphs_to_ufo_files(MINIMAL_GLYPHS3).unwrap();
        assert_eq!(result.family_name, "Test Sans");
        assert!(result.warnings.is_empty(), "{:?}", result.warnings);
        let paths: Vec<&str> = result.files.iter().map(|f| f.path.as_str()).collect();
        assert!(paths.contains(&"TestSans.designspace"));
        assert!(paths.contains(&"TestSans-Regular.ufo/fontinfo.plist"));
        assert!(paths.contains(&"TestSans-Bold.ufo/glyphs/A_.glif"));

        let glif = result
            .files
            .iter()
            .find(|f| f.path == "TestSans-Regular.ufo/glyphs/A_.glif")
            .unwrap();
        assert!(glif.text.contains("unicode hex=\"0041\""));
        // Closed contour: Glyphs' trailing start node becomes the
        // first UFO point.
        assert!(
            glif.text
                .contains("<point x=\"600\" y=\"0\" type=\"line\"/>")
        );
        assert!(glif.text.contains("anchor"));

        let aacute = result
            .files
            .iter()
            .find(|f| f.path == "TestSans-Regular.ufo/glyphs/A_acute.glif")
            .unwrap();
        assert!(aacute.text.contains("component base=\"A\""));

        let kerning = result
            .files
            .iter()
            .find(|f| f.path == "TestSans-Regular.ufo/kerning.plist")
            .unwrap();
        assert!(kerning.text.contains("public.kern1.A"));
        assert!(kerning.text.contains("public.kern2.A"));
        assert!(kerning.text.contains("-20"));

        let groups = result
            .files
            .iter()
            .find(|f| f.path == "TestSans-Regular.ufo/groups.plist")
            .unwrap();
        assert!(groups.text.contains("public.kern1.A"));

        let ds = result
            .files
            .iter()
            .find(|f| f.path == "TestSans.designspace")
            .unwrap();
        assert!(ds.text.contains("tag=\"wght\""));
        assert!(
            ds.text
                .contains("minimum=\"400\" maximum=\"700\" default=\"400\"")
        );
    }

    #[test]
    fn corner_and_cap_hints_import_into_corner_components_lib() {
        let text = r#"{
.formatVersion = 3;
familyName = SerifDemo;
fontMaster = (
{ id = m01; name = Regular; }
);
glyphs = (
{
glyphname = _corner.serif;
layers = (
{
layerId = m01;
shapes = (
{ closed = 1; nodes = ( (0,0,l), (40,0,l), (0,60,l) ); }
);
width = 100;
}
);
},
{
glyphname = I;
layers = (
{
layerId = m01;
hints = (
{ name = _corner.serif; origin = (0, 3); scale = (-1, 1); type = Corner; }
);
shapes = (
{ closed = 1; nodes = ( (50,0,l), (150,0,l), (150,700,l), (50,700,l) ); }
);
width = 200;
}
);
unicode = 73;
}
);
unitsPerEm = 1000;
}"#;
        let result = glyphs_to_ufo_files(text).expect("import glyphs with corner hint");
        let glif = result
            .files
            .iter()
            .find(|f| f.path.ends_with("/I_.glif"))
            .expect("I_.glif");
        assert!(
            glif.text.contains("com.runebender.cornerComponents"),
            "{}",
            glif.text
        );
        assert!(glif.text.contains("_corner.serif"), "{}", glif.text);
        let parsed = norad::Glyph::parse_raw(glif.text.as_bytes()).unwrap();
        let corners = crate::font::model::corner_components::CornerComponent::from_lib(&parsed.lib);
        assert_eq!(corners.len(), 1);
        assert_eq!(corners[0].name, "_corner.serif");
        // Glyphs closed contour origin (0, 3) rotates right by 1 into UFO point index 0.
        assert_eq!(corners[0].contour_index, 0);
        assert_eq!(corners[0].point_index, 0);
        assert_eq!(corners[0].scale, (-1.0, 1.0));
    }

    #[test]
    fn glyphs2_implicit_width_master_with_empty_axes_values_does_not_panic() {
        let narrow = glyphslib::glyphs2::Master {
            id: "m-narrow".into(),
            name: "Condensed".into(),
            width_value: 75,
            ..Default::default()
        };
        let normal = glyphslib::glyphs2::Master {
            id: "m-normal".into(),
            name: "Regular".into(),
            width_value: 100,
            ..Default::default()
        };
        let legacy = glyphslib::glyphs2::Glyphs2 {
            family_name: "WidthOnly".into(),
            masters: vec![narrow, normal],
            ..Default::default()
        };

        let upgraded = upgrade_source(GlyphsFont::Glyphs2(legacy));
        let GlyphsFont::Glyphs3(font) = upgraded else {
            panic!("expected Glyphs3 after upgrade");
        };
        assert_eq!(font.axes.len(), 1);
        assert_eq!(font.axes[0].tag, "wdth");
        assert_eq!(font.masters.len(), 2);
        assert_eq!(font.masters[0].axes_values, vec![75.0]);
        assert_eq!(font.masters[1].axes_values, vec![100.0]);
    }
}
