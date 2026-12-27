// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Direct in-memory codec lowering a [`lilufo::Document`] into a [`Project`] without temporary
//! UFO or `DesignSpace` files on disk.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use lilufo::evaluate::{
    NormalizedLoc, compute_master_supports, evaluate_glyph_with_options, evaluate_kerning,
    missing_orthogonal_brackets, normalize_location, support_scalar,
};
use lilufo::model::axes::{AxesDocument, BookmarkCoverage, CoordMap, LocationSpec};
use lilufo::model::glyph::{Contour, Glyph, Segment, SmoothKind};
use lilufo::model::kerning::{KerningDirection, KerningPair, KerningTable};
use lilufo::model::style::{StyleInfo, StyleMetricSample};

use super::lilufo::{
    BridgedBookmark, BridgedSpecimen, clean_f64, coord_key, fill_defaults, is_open_helper_contour,
    style_entry_for, write_bookmarks_to_lib, write_glyph_statuses_to_lib, write_specimens_to_lib,
};
use crate::font::model::contour_strokes::DefaultStrokeSpec;
use crate::font::model::designspace::CanonicalDesignspace;
use crate::font::project::Project;

/// Bridged editor metadata written directly into in-memory UFO and `DesignSpace` `lib` dicts.
#[derive(Clone, Debug, Default)]
pub(super) struct BridgedOpenMetadata {
    /// Named designspace bookmarks (`com.runebender.bookmarks`).
    pub(super) bookmarks: Vec<BridgedBookmark>,
    /// Per-glyph workflow statuses (`com.runebender.glyphStatus`).
    pub(super) glyph_statuses: BTreeMap<String, String>,
    /// Calibrated proof specimens (`com.runebender.specimens`).
    pub(super) specimens: Vec<BridgedSpecimen>,
    /// Default style stroke specification (`com.runebender.defaultStroke`).
    pub(super) default_stroke: Option<DefaultStrokeSpec>,
}

struct MasterEntry {
    label: String,
    loc: CoordMap,
    base_key: Vec<(String, i64)>,
}

type VariantRule = (String, String, String, BTreeMap<String, [f64; 2]>);

struct MasterBuildContext<'a> {
    doc: &'a lilufo::Document,
    eval_doc: &'a lilufo::Document,
    active_axes: Option<&'a AxesDocument>,
    style_info: &'a StyleInfo,
    glyph_order: &'a [String],
    glyphs: &'a BTreeMap<String, Glyph>,
    ps_names: &'a BTreeMap<String, String>,
    skip_export: &'a [String],
    merged_kerning: &'a KerningTable,
    all_kerning: &'a BTreeMap<String, KerningTable>,
    is_static_single: bool,
    bridged: &'a BridgedOpenMetadata,
}

struct DesignspaceBuildContext<'a> {
    axes_doc: Option<&'a AxesDocument>,
    family_name: &'a str,
    stat: Option<&'a lilufo::model::font::StatTable>,
    sources: &'a [(String, String, CoordMap)],
    variant_rules: &'a [VariantRule],
    ps_names: &'a BTreeMap<String, String>,
    skip_export: &'a [String],
    bridged: &'a BridgedOpenMetadata,
}

/// Build an in-memory [`Project`] directly from a [`lilufo::Document`] and resolved style key.
///
/// Matches `lilufo::export_designspace_masters_only` semantics with zero filesystem writes,
/// preserving authored full and sparse masters, orthogonal default brackets, contour and node
/// identifiers, vertical metrics, kerning, features, `rvrn` variant rules, and `avar2` mappings.
pub(super) fn build_project_in_memory(
    doc: &lilufo::Document,
    style_key: Option<&str>,
    bridged: &BridgedOpenMetadata,
) -> Result<(Project, Vec<String>), String> {
    let (_, style_info, kerning_map, glyphs) =
        style_entry_for(doc, style_key).ok_or_else(|| match style_key {
            Some(want) => format!("style {want:?} not found"),
            None => "document defines no styles".to_owned(),
        })?;

    let axes = style_info.axes.as_ref().or(doc.axes.as_ref());
    let default_loc = axes.map(AxesDocument::default_location).unwrap_or_default();

    // 1. Collect authored master locations (default + full/sparse samples + variants + metric
    //    samples + missing orthogonal default brackets), without synthetic HOI intermediate peaks.
    let mut master_locs: Vec<MasterEntry> = Vec::new();
    let mut seen_keys: BTreeSet<Vec<(String, i64)>> = BTreeSet::new();
    let mut full_master_keys: BTreeSet<Vec<(String, i64)>> = BTreeSet::new();
    let mut sparse_glyphs_by_loc: BTreeMap<Vec<(String, i64)>, BTreeSet<String>> = BTreeMap::new();

    let mut push_loc = |label: String, loc: CoordMap, mark_full: bool| {
        let filled = fill_defaults(axes, &loc);
        let key = coord_key(&filled);
        if mark_full {
            full_master_keys.insert(key.clone());
        }
        if seen_keys.insert(key.clone()) {
            master_locs.push(MasterEntry {
                label,
                loc: filled,
                base_key: key,
            });
        }
    };

    push_loc("Default".to_owned(), default_loc.clone(), true);

    let mut full_sample_locs: Vec<CoordMap> = vec![default_loc.clone()];
    let mut collect_sample =
        |owner_glyph: &str, sample: &lilufo::model::glyph::Sample| -> Result<(), String> {
            let loc = sample.at.resolve(axes)?;
            let filled = fill_defaults(axes, &loc);
            let key = coord_key(&filled);
            sparse_glyphs_by_loc
                .entry(key.clone())
                .or_default()
                .insert(owner_glyph.to_owned());

            let sparse = is_sparse_sample(sample, axes, &key);
            if !sparse
                && !full_sample_locs
                    .iter()
                    .any(|existing| coord_key(existing) == key)
            {
                full_sample_locs.push(filled);
            }
            push_loc(sample.id.clone(), loc, !sparse);
            Ok(())
        };

    for (gname, glyph) in glyphs {
        for sample in &glyph.samples {
            collect_sample(gname, sample)?;
        }
        for variant in &glyph.variants {
            let alt_name = format!("{gname}.{}", variant.id);
            for sample in &variant.samples {
                collect_sample(&alt_name, sample)?;
            }
        }
    }
    for (midx, ms) in style_info.metric_samples.iter().enumerate() {
        let loc = ms.at.resolve(axes)?;
        push_loc(format!("MetricSample{midx}"), loc, true);
    }

    let brackets = missing_orthogonal_brackets(axes, &default_loc, &full_sample_locs);
    for (idx, (u_loc, _, _, _)) in brackets.into_iter().enumerate() {
        push_loc(format!("AutoSupport{idx}"), u_loc, true);
    }

    // 2. Determine glyph order, production names, skip-export list, and variant alternates.
    let mut glyph_order = resolve_glyph_order(doc, glyphs);
    let mut ps_names: BTreeMap<String, String> = BTreeMap::new();
    let mut skip_export: Vec<String> = Vec::new();
    let mut variant_rules: Vec<VariantRule> = Vec::new();
    let mut extra_variant_glyphs: BTreeMap<String, Glyph> = BTreeMap::new();

    for gname in glyph_order.clone() {
        if let Some(glyph) = glyphs.get(&gname) {
            if let Some(pname) = &glyph.production_name {
                ps_names.insert(gname.clone(), pname.clone());
            }
            if !glyph.export {
                skip_export.push(gname.clone());
            }
            for variant in &glyph.variants {
                let alt_name = format!("{gname}.{}", variant.id);
                if !glyphs.contains_key(&alt_name) && !extra_variant_glyphs.contains_key(&alt_name)
                {
                    let mut alt_glyph = glyph.clone();
                    alt_glyph.unicodes.clear();
                    alt_glyph.production_name = None;
                    alt_glyph.origin = variant.origin.clone();
                    alt_glyph.samples = variant.samples.clone();
                    alt_glyph.trajectories = variant.trajectories.clone();
                    alt_glyph.variants.clear();
                    extra_variant_glyphs.insert(alt_name.clone(), alt_glyph);
                    glyph_order.push(alt_name.clone());
                }
                variant_rules.push((
                    format!("variant_{gname}_{}", variant.id),
                    gname.clone(),
                    alt_name,
                    variant.when.clone(),
                ));
            }
        }
    }

    let mut export_glyphs: BTreeMap<String, Glyph> = BTreeMap::new();
    for (name, glyph) in glyphs {
        let mut clean = glyph.clone();
        clean.variants.clear();
        export_glyphs.insert(name.clone(), clean);
    }
    export_glyphs.extend(extra_variant_glyphs);

    let merged_kerning = merge_horizontal_kerning(kerning_map);
    let has_axes = axes.is_some_and(|a| !a.axes.is_empty());
    let is_static_single = !has_axes && master_locs.len() <= 1;

    // Single-style evaluation wrapper matching `export_designspace_masters_only`.
    // Clear `avar2` on both root and per-style axes of the evaluation copy because masters live in
    // pre-coupling designspace coordinates when `<mappings>` is present.
    let mut eval_style = style_info.clone();
    if let Some(style_axes) = eval_style.axes.as_mut() {
        style_axes.avar2.clear();
    }
    let mut eval_doc = doc.clone();
    eval_doc.axes = axes.cloned().map(|mut a| {
        a.avar2.clear();
        a
    });
    eval_doc.styles.clear();
    eval_doc.style = Some(eval_style);
    eval_doc.glyphs = export_glyphs.clone();

    // 3. Build each master `norad::Font` directly in memory.
    let family_name = doc.font.family_name.primary();
    let family_slug = sanitize_filename(family_name);
    let mut ds_sources: Vec<(String, String, CoordMap)> = Vec::with_capacity(master_locs.len());
    let mut ufo_sources: Vec<(String, norad::Font, PathBuf)> =
        Vec::with_capacity(master_locs.len());
    let mut used_style_labels: BTreeSet<String> = BTreeSet::new();
    let mut used_ufo_filenames: BTreeSet<String> = BTreeSet::new();

    let master_ctx = MasterBuildContext {
        doc,
        eval_doc: &eval_doc,
        active_axes: axes,
        style_info,
        glyph_order: &glyph_order,
        glyphs: &export_glyphs,
        ps_names: &ps_names,
        skip_export: &skip_export,
        merged_kerning: &merged_kerning,
        all_kerning: kerning_map,
        is_static_single,
        bridged,
    };

    for (idx, entry) in master_locs.iter().enumerate() {
        let raw_label = if idx == 0 {
            bookmark_name_for_loc(axes, &entry.loc).unwrap_or_else(|| style_info.name.clone())
        } else {
            bookmark_name_for_loc(axes, &entry.loc)
                .unwrap_or_else(|| sanitize_filename(&entry.label))
        };
        let style_label = unique_master_label(&raw_label, idx, &mut used_style_labels);
        let ufo_filename =
            unique_ufo_filename(&family_slug, &style_label, idx, &mut used_ufo_filenames);
        let is_sparse_master = idx > 0
            && !full_master_keys.contains(&entry.base_key)
            && sparse_glyphs_by_loc
                .get(&entry.base_key)
                .is_some_and(|set| !set.is_empty());

        let ufo = if is_sparse_master {
            let sparse_glyphs = sparse_glyphs_by_loc
                .get(&entry.base_key)
                .expect("checked non-empty sparse glyph set");
            build_sparse_master_font(&master_ctx, &style_label, &entry.loc, sparse_glyphs)?
        } else {
            build_full_master_font(&master_ctx, &style_label, &entry.loc, idx == 0)?
        };

        ds_sources.push((style_label, ufo_filename.clone(), entry.loc.clone()));
        ufo_sources.push((ufo_filename.clone(), ufo, PathBuf::from(ufo_filename)));
    }

    if ufo_sources.is_empty() {
        return Err("lilufo source produced no master UFO".into());
    }

    let mut warnings = Vec::new();
    if is_static_single {
        let (_, font, source_path) = ufo_sources.remove(0);
        let project = Project::from_imported_ufo_boundary(source_path, &font)?;
        return Ok((project, warnings));
    }

    // 4. Build `DesignSpaceDocument` directly in memory.
    let ds_ctx = DesignspaceBuildContext {
        axes_doc: axes,
        family_name,
        stat: doc.font.stat.as_ref(),
        sources: &ds_sources,
        variant_rules: &variant_rules,
        ps_names: &ps_names,
        skip_export: &skip_export,
        bridged,
    };
    let mut ds_doc = build_designspace_document(&ds_ctx)?;

    if ds_doc.axis_mappings.is_some() && CanonicalDesignspace::from_norad(&ds_doc).is_err() {
        ds_doc.axis_mappings = None;
        ds_doc.format = 5.0;
        warnings.push(
            "Source defines axes.avar2 cross-axis mappings; stripped from the temporary editor view and preserved untouched on save."
                .into(),
        );
    }

    let project = Project::from_imported_designspace_boundary(ds_doc, ufo_sources)?;
    Ok((project, warnings))
}

fn build_sparse_master_font(
    ctx: &MasterBuildContext<'_>,
    style_label: &str,
    user_loc: &CoordMap,
    sparse_glyphs: &BTreeSet<String>,
) -> Result<norad::Font, String> {
    let mut ufo = norad::Font::new();
    ufo.font_info.family_name = Some(ctx.doc.font.family_name.primary().to_owned());
    ufo.font_info.style_name = Some(style_label.to_owned());
    ufo.font_info.units_per_em = Some(u32::from(ctx.doc.font.upm).into());

    for gname in ctx.glyph_order {
        if !sparse_glyphs.contains(gname) {
            continue;
        }
        let Some(glyph) = ctx.glyphs.get(gname) else {
            continue;
        };
        let eval = evaluate_glyph_with_options(ctx.eval_doc, None, gname, user_loc, false)?;
        let mark_rgba = resolve_mark_color_rgba(glyph, ctx.active_axes, user_loc);
        let ufo_glyph = build_norad_glyph(gname, glyph, &eval, mark_rgba.as_deref())?;
        ufo.default_layer_mut().insert_glyph(ufo_glyph);
    }

    Ok(ufo)
}

fn build_full_master_font(
    ctx: &MasterBuildContext<'_>,
    style_label: &str,
    user_loc: &CoordMap,
    is_default_master: bool,
) -> Result<norad::Font, String> {
    let mut ufo = norad::Font::new();

    populate_font_info(
        &mut ufo.font_info,
        ctx.doc,
        ctx.active_axes,
        ctx.style_info,
        style_label,
        user_loc,
    );
    populate_font_lib(
        &mut ufo.lib,
        ctx.doc,
        ctx.glyph_order,
        ctx.glyphs,
        ctx.ps_names,
        ctx.skip_export,
    );
    if is_default_master {
        if !ctx.bridged.glyph_statuses.is_empty() {
            write_glyph_statuses_to_lib(&mut ufo.lib, &ctx.bridged.glyph_statuses);
        }
        if ctx.is_static_single {
            if !ctx.bridged.bookmarks.is_empty() {
                write_bookmarks_to_lib(&mut ufo.lib, &ctx.bridged.bookmarks);
            }
            if !ctx.bridged.specimens.is_empty() {
                write_specimens_to_lib(&mut ufo.lib, &ctx.bridged.specimens);
            }
            if ctx.bridged.default_stroke.is_some() {
                DefaultStrokeSpec::write_to_lib(ctx.bridged.default_stroke.as_ref(), &mut ufo.lib);
            }
        }
    }

    // Horizontal kerning groups (`public.kern1.*`, `public.kern2.*`).
    for (group, members) in &ctx.merged_kerning.groups_first {
        let key = if group.starts_with("public.kern1.") {
            group.clone()
        } else {
            format!("public.kern1.{}", group.trim_start_matches('@'))
        };
        if let Ok(name) = norad::Name::new(&key) {
            let member_names = members
                .iter()
                .filter_map(|member| norad::Name::new(member).ok())
                .collect();
            ufo.groups.insert(name, member_names);
        }
    }
    for (group, members) in &ctx.merged_kerning.groups_second {
        let key = if group.starts_with("public.kern2.") {
            group.clone()
        } else {
            format!("public.kern2.{}", group.trim_start_matches('@'))
        };
        if let Ok(name) = norad::Name::new(&key) {
            let member_names = members
                .iter()
                .filter_map(|member| norad::Name::new(member).ok())
                .collect();
            ufo.groups.insert(name, member_names);
        }
    }

    // Evaluated per-master horizontal kerning pairs.
    let eval_kern = evaluate_kerning(ctx.active_axes, ctx.merged_kerning, user_loc)?;
    for ((first, second), val) in eval_kern {
        let f_key = normalize_kern_key(&first, 1);
        let s_key = normalize_kern_key(&second, 2);
        if let (Ok(first_name), Ok(second_name)) =
            (norad::Name::new(&f_key), norad::Name::new(&s_key))
        {
            ufo.kerning
                .entry(first_name)
                .or_default()
                .insert(second_name, clean_f64(val));
        }
    }

    // OpenType features (`features/main.fea` + vertical `vkrn` kerning).
    let vkrn_fea =
        render_vertical_kerning_fea(ctx.active_axes, ctx.all_kerning, user_loc, ctx.glyphs)?;
    let main_fea = ctx
        .doc
        .features
        .as_ref()
        .and_then(|features| features.main_fea.as_deref());
    match (main_fea, vkrn_fea.is_empty()) {
        (Some(main), true) => ufo.features = main.to_owned(),
        (Some(main), false) => {
            let mut combined = main.to_owned();
            combined.push('\n');
            combined.push_str(&vkrn_fea);
            ufo.features = combined;
        }
        (None, false) => ufo.features = vkrn_fea,
        (None, true) => {}
    }

    for gname in ctx.glyph_order {
        let Some(glyph) = ctx.glyphs.get(gname) else {
            continue;
        };
        let eval = evaluate_glyph_with_options(ctx.eval_doc, None, gname, user_loc, false)?;
        let mark_rgba = resolve_mark_color_rgba(glyph, ctx.active_axes, user_loc);
        let ufo_glyph = build_norad_glyph(gname, glyph, &eval, mark_rgba.as_deref())?;
        ufo.default_layer_mut().insert_glyph(ufo_glyph);
    }

    Ok(ufo)
}

fn populate_font_info(
    info: &mut norad::FontInfo,
    doc: &lilufo::Document,
    active_axes: Option<&AxesDocument>,
    style: &StyleInfo,
    style_label: &str,
    user_loc: &CoordMap,
) {
    let vm = &style.vertical_metrics;
    let default_loc = active_axes
        .map(AxesDocument::default_location)
        .unwrap_or_default();
    let interp_i16 =
        |base: Option<i16>, extract: fn(&StyleMetricSample) -> Option<i16>| -> Option<i16> {
            let base_v = base?;
            if style.metric_samples.is_empty() {
                return Some(base_v);
            }
            let mut norms: Vec<NormalizedLoc> = vec![NormalizedLoc::new()];
            let mut vals: Vec<f64> = vec![f64::from(base_v)];
            for ms in &style.metric_samples {
                if let Some(v) = extract(ms)
                    && let Ok(loc) = ms.at.resolve(active_axes)
                {
                    let norm = normalize_location(active_axes, &default_loc, &loc);
                    if !norm.is_empty() {
                        norms.push(norm);
                        vals.push(f64::from(v));
                    }
                }
            }
            if norms.len() == 1 {
                return Some(base_v);
            }
            let (order, supports) = compute_master_supports(&norms);
            let mut deltas = vec![0.0; order.len()];
            for (pos_i, &idx_i) in order.iter().enumerate() {
                let mut delta = vals[idx_i];
                for pos_j in 0..pos_i {
                    let s = support_scalar(&supports[pos_j], &norms[idx_i]);
                    if s != 0.0 {
                        delta -= s * deltas[pos_j];
                    }
                }
                deltas[pos_i] = delta;
            }
            let q_norm = normalize_location(active_axes, &default_loc, user_loc);
            let mut out_v = 0.0;
            for (pos, &delta) in deltas.iter().enumerate() {
                let s = support_scalar(&supports[pos], &q_norm);
                if s != 0.0 {
                    out_v += s * delta;
                }
            }
            Some(out_v.round() as i16)
        };

    let asc = interp_i16(Some(style.ascender.unwrap_or(vm.typo_ascender)), |m| {
        m.ascender
    })
    .unwrap_or(vm.typo_ascender);
    let desc = interp_i16(Some(style.descender.unwrap_or(vm.typo_descender)), |m| {
        m.descender
    })
    .unwrap_or(vm.typo_descender);
    let cap_height = interp_i16(style.cap_height, |m| m.cap_height);
    let x_height = interp_i16(style.x_height, |m| m.x_height);
    let underline_position = interp_i16(style.underline_position, |m| m.underline_position);
    let underline_thickness = interp_i16(style.underline_thickness, |m| m.underline_thickness);
    let strikeout_position = interp_i16(style.strikeout_position, |m| m.strikeout_position);
    let strikeout_size = interp_i16(style.strikeout_size, |m| m.strikeout_size);
    let caret_offset = interp_i16(style.caret_offset, |m| m.caret_offset);

    info.family_name = Some(doc.font.family_name.primary().to_owned());
    info.style_name = Some(style_label.to_owned());
    info.units_per_em = Some(u32::from(doc.font.upm).into());
    info.version_major = Some(i32::from(doc.font.version[0]));
    info.version_minor = Some(u32::from(doc.font.version[1]));
    info.ascender = Some(f64::from(asc));
    info.descender = Some(f64::from(desc));
    info.cap_height = cap_height.map(f64::from);
    info.x_height = x_height.map(f64::from);
    info.italic_angle = Some(clean_f64(style.italic_angle));
    info.copyright = doc.font.license.copyright.clone();
    info.open_type_head_created = doc.font.created.clone();

    info.open_type_hhea_ascender = Some(i32::from(vm.hhea_ascender));
    info.open_type_hhea_descender = Some(i32::from(vm.hhea_descender));
    info.open_type_hhea_line_gap = Some(i32::from(vm.hhea_line_gap));
    info.open_type_hhea_caret_offset = caret_offset.map(i32::from);

    if let Some(names) = &doc.font.names {
        info.open_type_name_designer = names.designer.clone();
        info.open_type_name_designer_url = names.designer_url.clone();
        info.open_type_name_manufacturer = names.manufacturer.clone();
        info.open_type_name_manufacturer_url = names.manufacturer_url.clone();
        info.open_type_name_description = names.description.clone();
        info.open_type_name_sample_text = names.sample_text.clone();
        info.trademark = names.trademark.clone();
    }

    if let Some(text) = &doc.font.license.text {
        info.open_type_name_license = Some(text.clone());
    } else if doc.font.license.spdx == "OFL-1.1" {
        info.open_type_name_license = Some(
            "This Font Software is licensed under the SIL Open Font License, Version 1.1. This license is available with a FAQ at: https://scripts.sil.org/OFL"
                .to_owned(),
        );
    }
    if let Some(url) = &doc.font.license.url {
        info.open_type_name_license_url = Some(url.clone());
    } else if doc.font.license.spdx == "OFL-1.1" {
        info.open_type_name_license_url = Some("https://scripts.sil.org/OFL".to_owned());
    }

    if let Some(panose) = style.os2_panose {
        info.open_type_os2_panose = Some(norad::fontinfo::Os2Panose {
            family_type: u32::from(panose[0]),
            serif_style: u32::from(panose[1]),
            weight: u32::from(panose[2]),
            proportion: u32::from(panose[3]),
            contrast: u32::from(panose[4]),
            stroke_variation: u32::from(panose[5]),
            arm_style: u32::from(panose[6]),
            letterform: u32::from(panose[7]),
            midline: u32::from(panose[8]),
            x_height: u32::from(panose[9]),
        });
    }

    let mut os2_sel: BTreeSet<u8> = style
        .os2_selection
        .iter()
        .filter_map(|&bit| u8::try_from(bit).ok())
        .collect();
    if vm.use_typo_metrics {
        os2_sel.insert(7);
    }
    if !os2_sel.is_empty() {
        info.open_type_os2_selection = Some(os2_sel.into_iter().collect());
    }

    info.open_type_os2_strikeout_position = strikeout_position.map(i32::from);
    info.open_type_os2_strikeout_size = strikeout_size.map(i32::from);

    let mut fs_type_bits = Vec::new();
    if let Some(fs_type) = style.os2_fs_type
        && fs_type != 0
    {
        for bit in 0..16_u8 {
            if (fs_type & (1_u16 << bit)) != 0 {
                fs_type_bits.push(bit);
            }
        }
    }
    info.open_type_os2_type = Some(fs_type_bits);

    info.open_type_os2_typo_ascender = Some(i32::from(vm.typo_ascender));
    info.open_type_os2_typo_descender = Some(i32::from(vm.typo_descender));
    info.open_type_os2_typo_line_gap = Some(i32::from(vm.typo_line_gap));
    info.open_type_os2_vendor_id = doc.font.vendor_id.clone();
    info.open_type_os2_weight_class = Some(u32::from(style.os2_weight_class.unwrap_or(400)));
    info.open_type_os2_width_class =
        Some(os2_width_class_from_u16(style.os2_width_class.unwrap_or(5)));
    info.open_type_os2_win_ascent = Some(u32::from(vm.win_ascent));
    info.open_type_os2_win_descent = Some(u32::from(vm.win_descent));

    if let Some(hint) = &style.hinting {
        if !hint.gasp.is_empty() {
            info.open_type_gasp_range_records = Some(
                hint.gasp
                    .iter()
                    .map(|rec| norad::fontinfo::GaspRangeRecord {
                        range_max_ppem: u32::from(rec.max_ppem),
                        range_gasp_behavior: rec
                            .behavior
                            .iter()
                            .filter_map(|&bit| gasp_behavior_from_u16(bit))
                            .collect(),
                    })
                    .collect(),
            );
        }
        if !hint.blue_values.is_empty() {
            info.postscript_blue_values =
                Some(hint.blue_values.iter().map(|&v| f64::from(v)).collect());
        }
        if !hint.other_blues.is_empty() {
            info.postscript_other_blues =
                Some(hint.other_blues.iter().map(|&v| f64::from(v)).collect());
        }
        if !hint.family_blues.is_empty() {
            info.postscript_family_blues =
                Some(hint.family_blues.iter().map(|&v| f64::from(v)).collect());
        }
        if !hint.family_other_blues.is_empty() {
            info.postscript_family_other_blues = Some(
                hint.family_other_blues
                    .iter()
                    .map(|&v| f64::from(v))
                    .collect(),
            );
        }
        info.postscript_blue_scale = hint.blue_scale;
        info.postscript_blue_shift = hint.blue_shift.map(f64::from);
        info.postscript_blue_fuzz = hint.blue_fuzz.map(f64::from);
        if !hint.stem_snap_h.is_empty() {
            info.postscript_stem_snap_h =
                Some(hint.stem_snap_h.iter().map(|&v| f64::from(v)).collect());
        }
        if !hint.stem_snap_v.is_empty() {
            info.postscript_stem_snap_v =
                Some(hint.stem_snap_v.iter().map(|&v| f64::from(v)).collect());
        }
    }

    if style.is_fixed_pitch {
        info.postscript_is_fixed_pitch = Some(true);
    }
    info.postscript_underline_position = underline_position.map(f64::from);
    info.postscript_underline_thickness = underline_thickness.map(f64::from);
}

fn os2_width_class_from_u16(value: u16) -> norad::fontinfo::Os2WidthClass {
    use norad::fontinfo::Os2WidthClass as Ufo;
    match value {
        1 => Ufo::UltraCondensed,
        2 => Ufo::ExtraCondensed,
        3 => Ufo::Condensed,
        4 => Ufo::SemiCondensed,
        6 => Ufo::SemiExpanded,
        7 => Ufo::Expanded,
        8 => Ufo::ExtraExpanded,
        9 => Ufo::UltraExpanded,
        _ => Ufo::Normal,
    }
}

fn gasp_behavior_from_u16(bit: u16) -> Option<norad::fontinfo::GaspBehavior> {
    use norad::fontinfo::GaspBehavior;
    match bit {
        0 => Some(GaspBehavior::Gridfit),
        1 => Some(GaspBehavior::DoGray),
        2 => Some(GaspBehavior::SymmetricGridfit),
        3 => Some(GaspBehavior::SymmetricSmoothing),
        _ => None,
    }
}

fn json_to_plist_value(value: &serde_json::Value) -> plist::Value {
    match value {
        serde_json::Value::Null => plist::Value::String(String::new()),
        serde_json::Value::Bool(b) => plist::Value::Boolean(*b),
        serde_json::Value::Number(number) => {
            if let Some(i) = number.as_i64() {
                plist::Value::Integer(i.into())
            } else if let Some(u) = number.as_u64() {
                plist::Value::Integer(u.into())
            } else if let Some(f) = number.as_f64() {
                plist::Value::Real(if f == 0.0 { 0.0 } else { f })
            } else {
                plist::Value::Real(0.0)
            }
        }
        serde_json::Value::String(text) => plist::Value::String(text.clone()),
        serde_json::Value::Array(items) => {
            plist::Value::Array(items.iter().map(json_to_plist_value).collect())
        }
        serde_json::Value::Object(map) => {
            let mut dict = plist::Dictionary::new();
            for (k, v) in map {
                dict.insert(k.clone(), json_to_plist_value(v));
            }
            plist::Value::Dictionary(dict)
        }
    }
}

fn populate_font_lib(
    lib: &mut plist::Dictionary,
    doc: &lilufo::Document,
    glyph_order: &[String],
    glyphs: &BTreeMap<String, Glyph>,
    ps_names: &BTreeMap<String, String>,
    skip_export: &[String],
) {
    if let Some(policy) = &doc.font.compile_policy {
        if !policy.feature_writers.is_empty() {
            lib.insert(
                "com.github.googlei18n.ufo2ft.featureWriters".into(),
                json_to_plist_value(&serde_json::Value::Array(policy.feature_writers.clone())),
            );
        }
        if !policy.ufo2ft_filters.is_empty() {
            lib.insert(
                "com.github.googlei18n.ufo2ft.filters".into(),
                json_to_plist_value(&serde_json::Value::Array(policy.ufo2ft_filters.clone())),
            );
        }
    }

    lib.insert(
        "public.glyphOrder".into(),
        plist::Value::Array(
            glyph_order
                .iter()
                .map(|name| plist::Value::String(name.clone()))
                .collect(),
        ),
    );

    let mut opentype_cats = plist::Dictionary::new();
    for (name, glyph) in glyphs {
        if let Some(cat) = glyph.opentype_category.as_deref() {
            opentype_cats.insert(name.clone(), plist::Value::String(cat.to_owned()));
        }
    }
    if !opentype_cats.is_empty() {
        lib.insert(
            "public.openTypeCategories".into(),
            plist::Value::Dictionary(opentype_cats),
        );
    }

    if !doc.font.meta_languages.is_empty() {
        let mut meta = plist::Dictionary::new();
        for (tag, langs) in &doc.font.meta_languages {
            meta.insert(
                tag.clone(),
                plist::Value::Array(
                    langs
                        .iter()
                        .map(|lang| plist::Value::String(lang.clone()))
                        .collect(),
                ),
            );
        }
        lib.insert("public.openTypeMeta".into(), plist::Value::Dictionary(meta));
    }

    if !ps_names.is_empty() {
        let mut dict = plist::Dictionary::new();
        for (k, v) in ps_names {
            dict.insert(k.clone(), plist::Value::String(v.clone()));
        }
        lib.insert(
            "public.postscriptNames".into(),
            plist::Value::Dictionary(dict),
        );
    }

    if !skip_export.is_empty() {
        lib.insert(
            "public.skipExportGlyphs".into(),
            plist::Value::Array(
                skip_export
                    .iter()
                    .map(|name| plist::Value::String(name.clone()))
                    .collect(),
            ),
        );
    }

    let mut uvs_map: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for (gname, glyph) in glyphs {
        for [base, sel] in &glyph.variation_sequences {
            let sel_hex = sel
                .trim()
                .strip_prefix("U+")
                .or_else(|| sel.trim().strip_prefix("u+"))
                .unwrap_or(sel.trim())
                .to_ascii_uppercase();
            let base_hex = base
                .trim()
                .strip_prefix("U+")
                .or_else(|| base.trim().strip_prefix("u+"))
                .unwrap_or(base.trim())
                .to_ascii_uppercase();
            uvs_map
                .entry(sel_hex)
                .or_default()
                .insert(base_hex, gname.clone());
        }
    }
    if !uvs_map.is_empty() {
        let mut uvs_dict = plist::Dictionary::new();
        for (sel_hex, bases) in uvs_map {
            let mut base_dict = plist::Dictionary::new();
            for (base_hex, gname) in bases {
                base_dict.insert(base_hex, plist::Value::String(gname));
            }
            uvs_dict.insert(sel_hex, plist::Value::Dictionary(base_dict));
        }
        lib.insert(
            "public.unicodeVariationSequences".into(),
            plist::Value::Dictionary(uvs_dict),
        );
    }
}

fn build_norad_glyph(
    gname: &str,
    glyph_src: &Glyph,
    eval: &lilufo::EvaluatedGlyph,
    mark_color_rgba: Option<&str>,
) -> Result<norad::Glyph, String> {
    let valid_name = norad::Name::new(gname)
        .map_err(|error| format!("invalid glyph name {gname:?}: {error}"))?;
    let mut glyph = norad::Glyph::new(valid_name.as_str());
    glyph.width = clean_f64(eval.width);
    if let Some(va) = eval.v_advance {
        glyph.height = clean_f64(va);
    }
    if let Some(vo) = glyph_src.origin.v_origin
        && vo.is_finite()
    {
        glyph.lib.insert(
            "public.verticalOrigin".into(),
            plist::Value::Real(clean_f64(vo)),
        );
    }

    for unicode in &glyph_src.unicodes {
        let hex = unicode
            .trim()
            .strip_prefix("U+")
            .or_else(|| unicode.trim().strip_prefix("u+"))
            .unwrap_or(unicode.trim());
        if let Ok(code) = u32::from_str_radix(hex, 16)
            && let Some(ch) = char::from_u32(code)
        {
            glyph.codepoints.insert(ch);
        }
    }

    for (aname, pos) in &eval.anchors {
        let anchor_name = norad::Name::new(aname).ok();
        glyph.anchors.push(norad::Anchor::new(
            clean_f64(pos[0]),
            clean_f64(pos[1]),
            anchor_name,
            None,
            None,
        ));
    }

    for comp in &eval.components {
        if let Ok(base) = norad::Name::new(&comp.base) {
            let m = comp.to_affine();
            let transform = norad::AffineTransform {
                x_scale: m[0],
                xy_scale: m[1],
                yx_scale: m[2],
                y_scale: m[3],
                x_offset: clean_f64(m[4]),
                y_offset: clean_f64(m[5]),
            };
            glyph
                .components
                .push(norad::Component::new(base, transform, None));
        }
    }

    let mut used_ids: BTreeSet<String> = BTreeSet::new();
    for contour in &glyph_src.origin.contours {
        if is_open_helper_contour(contour) {
            continue;
        }
        let Some(rows) = eval.contour_rows.get(&contour.id) else {
            continue;
        };
        if let Some(ufo_contour) = build_norad_contour(contour, rows, &mut used_ids) {
            glyph.contours.push(ufo_contour);
        }
    }

    if let Some(rgba) = mark_color_rgba {
        glyph.lib.insert(
            "public.markColor".into(),
            plist::Value::String(rgba.to_owned()),
        );
    }

    Ok(glyph)
}

fn unique_norad_identifier(
    raw: &str,
    used_ids: &mut BTreeSet<String>,
) -> Option<norad::Identifier> {
    if !used_ids.insert(raw.to_owned()) {
        return None;
    }
    norad::Identifier::new(raw).ok()
}

fn build_norad_contour(
    contour: &Contour,
    rows: &BTreeMap<String, Vec<[f64; 2]>>,
    used_ids: &mut BTreeSet<String>,
) -> Option<norad::Contour> {
    if contour.segments.is_empty() {
        return None;
    }
    let close_type = match contour.segments.last() {
        Some(Segment::Close) => norad::PointType::Line,
        Some(Segment::CloseCubic { .. }) => norad::PointType::Curve,
        Some(Segment::CloseQuad { .. }) => norad::PointType::QCurve,
        _ => norad::PointType::Move,
    };

    let contour_ident = unique_norad_identifier(&contour.id, used_ids);
    let mut points = Vec::new();

    for seg in &contour.segments {
        let smooth = seg
            .attrs()
            .and_then(|attrs| attrs.smooth)
            .is_some_and(|kind| matches!(kind, SmoothKind::G1 | SmoothKind::G2));

        match seg {
            Segment::Move { id, .. } => {
                let pt = *rows.get(id)?.first()?;
                let ident = unique_norad_identifier(&format!("{}.{id}", contour.id), used_ids);
                points.push(norad::ContourPoint::new(
                    clean_f64(pt[0]),
                    clean_f64(pt[1]),
                    close_type,
                    smooth,
                    None,
                    ident,
                ));
            }
            Segment::Line { id, .. } | Segment::Hyper { id, .. } => {
                let pt = *rows.get(id)?.first()?;
                let ident = unique_norad_identifier(&format!("{}.{id}", contour.id), used_ids);
                points.push(norad::ContourPoint::new(
                    clean_f64(pt[0]),
                    clean_f64(pt[1]),
                    norad::PointType::Line,
                    smooth,
                    None,
                    ident,
                ));
            }
            Segment::Cubic { id, .. } => {
                let pts = rows.get(id)?;
                if pts.len() != 3 {
                    return None;
                }
                let ident = unique_norad_identifier(&format!("{}.{id}", contour.id), used_ids);
                points.push(norad::ContourPoint::new(
                    clean_f64(pts[0][0]),
                    clean_f64(pts[0][1]),
                    norad::PointType::OffCurve,
                    false,
                    None,
                    None,
                ));
                points.push(norad::ContourPoint::new(
                    clean_f64(pts[1][0]),
                    clean_f64(pts[1][1]),
                    norad::PointType::OffCurve,
                    false,
                    None,
                    None,
                ));
                points.push(norad::ContourPoint::new(
                    clean_f64(pts[2][0]),
                    clean_f64(pts[2][1]),
                    norad::PointType::Curve,
                    smooth,
                    None,
                    ident,
                ));
            }
            Segment::Quad { id, .. } => {
                let pts = rows.get(id)?;
                let (&end, controls) = pts.split_last()?;
                let ident = unique_norad_identifier(&format!("{}.{id}", contour.id), used_ids);
                for &ctrl in controls {
                    points.push(norad::ContourPoint::new(
                        clean_f64(ctrl[0]),
                        clean_f64(ctrl[1]),
                        norad::PointType::OffCurve,
                        false,
                        None,
                        None,
                    ));
                }
                points.push(norad::ContourPoint::new(
                    clean_f64(end[0]),
                    clean_f64(end[1]),
                    norad::PointType::QCurve,
                    smooth,
                    None,
                    ident,
                ));
            }
            Segment::Close => {}
            Segment::CloseCubic { .. } | Segment::CloseQuad { .. } => {
                if let Some(pts) = rows.get("Z") {
                    for &ctrl in pts {
                        points.push(norad::ContourPoint::new(
                            clean_f64(ctrl[0]),
                            clean_f64(ctrl[1]),
                            norad::PointType::OffCurve,
                            false,
                            None,
                            None,
                        ));
                    }
                }
            }
            Segment::QuadRing { id, .. } => {
                for &ctrl in rows.get(id)? {
                    points.push(norad::ContourPoint::new(
                        clean_f64(ctrl[0]),
                        clean_f64(ctrl[1]),
                        norad::PointType::OffCurve,
                        false,
                        None,
                        None,
                    ));
                }
            }
        }
    }

    Some(norad::Contour::new(points, contour_ident))
}

fn build_designspace_document(
    ctx: &DesignspaceBuildContext<'_>,
) -> Result<norad::designspace::DesignSpaceDocument, String> {
    let DesignspaceBuildContext {
        axes_doc,
        family_name,
        stat,
        sources,
        variant_rules,
        ps_names,
        skip_export,
        bridged,
    } = *ctx;
    use norad::designspace::{
        Axis, AxisLabel, AxisMapping, AxisMappingEntry, AxisMappings, Condition, ConditionSet,
        DesignSpaceDocument, Dimension, Instance, LocationLabel, Rule, RuleProcessing, Rules,
        Source, Substitution,
    };

    let has_mappings = axes_doc.is_some_and(|axes| !axes.avar2.is_empty());
    let mut ds = DesignSpaceDocument {
        format: if has_mappings { 5.1 } else { 5.0 },
        ..Default::default()
    };

    if let Some(axes) = axes_doc {
        for ax in &axes.axes {
            let map = (!ax.map.is_empty()).then(|| {
                ax.map
                    .iter()
                    .map(|&[u, d]| AxisMapping {
                        input: clean_f64(u),
                        output: clean_f64(d),
                    })
                    .collect()
            });
            let axis_labels = stat
                .map(|stat_spec| {
                    stat_spec
                        .axis_values
                        .iter()
                        .filter(|av| av.axis.as_deref() == Some(ax.tag.as_str()))
                        .filter_map(|av| {
                            let user_value = av.value?;
                            Some(AxisLabel {
                                name: av.name.clone(),
                                user_value: clean_f64(user_value),
                                user_minimum: av.range_min.map(clean_f64),
                                user_maximum: av.range_max.map(clean_f64),
                                linked_user_value: av.linked_value.map(clean_f64),
                                elidable: av.elidable,
                                older_sibling: av.older_sibling,
                                ..Default::default()
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();

            ds.axes.push(Axis {
                name: ax.name.clone(),
                tag: ax.tag.clone(),
                minimum: Some(clean_f64(ax.min)),
                default: clean_f64(ax.default),
                maximum: Some(clean_f64(ax.max)),
                hidden: ax.hidden,
                map,
                axis_labels,
                ..Default::default()
            });
        }

        if has_mappings {
            let mut avar2_mappings: Vec<(CoordMap, BTreeSet<String>)> = Vec::new();
            let mut avar2_input_index: BTreeMap<Vec<(String, i64)>, usize> = BTreeMap::new();
            let default_axes_loc = axes.default_location();
            let default_axes_key = coord_key(&default_axes_loc);

            for rule in &axes.avar2 {
                let mut per_axis_stops: Vec<(String, Vec<f64>)> = Vec::new();
                for (tag, &[rmin, rpeak, rmax]) in &rule.when {
                    let Some(ax) = axes.axis(tag) else {
                        continue;
                    };
                    let peak_c = rpeak.clamp(ax.min, ax.max);
                    let mut stops = vec![peak_c];
                    for bound in [rmin, rmax] {
                        let b = bound.clamp(ax.min, ax.max);
                        if (b - peak_c).abs() > 1e-4
                            && (b - ax.default).abs() > 1e-4
                            && !stops.iter().any(|stop| (*stop - b).abs() < 1e-4)
                        {
                            stops.push(b);
                        }
                    }
                    per_axis_stops.push((tag.clone(), stops));
                }
                let mut combos: Vec<CoordMap> = vec![CoordMap::new()];
                for (tag, stops) in &per_axis_stops {
                    let mut next = Vec::new();
                    for base in &combos {
                        for &val in stops {
                            let mut combined = base.clone();
                            combined.insert(tag.clone(), val);
                            next.push(combined);
                        }
                    }
                    combos = next;
                    if combos.len() > 64 {
                        combos.truncate(64);
                    }
                }
                for in_loc in combos {
                    let filled_in = fill_defaults(Some(axes), &in_loc);
                    let fkey = coord_key(&filled_in);
                    if fkey == default_axes_key {
                        continue;
                    }
                    if let Some(&existing_idx) = avar2_input_index.get(&fkey) {
                        for tag in rule.set.keys() {
                            avar2_mappings[existing_idx].1.insert(tag.clone());
                        }
                    } else {
                        let idx = avar2_mappings.len();
                        avar2_input_index.insert(fkey, idx);
                        let targets: BTreeSet<String> = rule.set.keys().cloned().collect();
                        avar2_mappings.push((in_loc, targets));
                    }
                }
            }

            let mut entries = Vec::with_capacity(avar2_mappings.len());
            for (in_loc, target_tags) in avar2_mappings {
                let filled_in = fill_defaults(Some(axes), &in_loc);
                let eff = axes.apply_avar2(&filled_in);
                let input: Vec<Dimension> = in_loc
                    .iter()
                    .filter_map(|(tag, &val)| {
                        let ax = axes.axis(tag)?;
                        Some(Dimension {
                            name: ax.name.clone(),
                            xvalue: Some(clean_f64(ax.user_to_design(val))),
                            ..Default::default()
                        })
                    })
                    .collect();
                let output: Vec<Dimension> = target_tags
                    .iter()
                    .filter_map(|tag| {
                        let ax = axes.axis(tag)?;
                        let target = eff
                            .get(tag)
                            .copied()
                            .unwrap_or(ax.default)
                            .clamp(ax.min, ax.max);
                        Some(Dimension {
                            name: ax.name.clone(),
                            xvalue: Some(clean_f64(ax.user_to_design(target))),
                            ..Default::default()
                        })
                    })
                    .collect();
                entries.push(AxisMappingEntry {
                    description: None,
                    input,
                    output,
                });
            }
            if !entries.is_empty() {
                ds.axis_mappings = Some(AxisMappings {
                    description: None,
                    mappings: entries,
                });
            }
        }
    }

    let design_dimensions = |user_loc: &CoordMap| -> Vec<Dimension> {
        let Some(axes) = axes_doc else {
            return Vec::new();
        };
        axes.axes
            .iter()
            .map(|ax| {
                let u = user_loc.get(&ax.tag).copied().unwrap_or(ax.default);
                Dimension {
                    name: ax.name.clone(),
                    xvalue: Some(clean_f64(ax.user_to_design(u))),
                    ..Default::default()
                }
            })
            .collect()
    };

    for (style_label, filename, user_loc) in sources {
        ds.sources.push(Source {
            filename: filename.clone(),
            name: Some(format!("{family_name} {style_label}")),
            familyname: Some(family_name.to_owned()),
            stylename: Some(style_label.clone()),
            location: design_dimensions(user_loc),
            ..Default::default()
        });
    }

    if let Some(axes) = axes_doc {
        for inst in &axes.instances {
            let loc = inst.at.resolve(Some(axes))?;
            let inst_family = inst.family_name.as_deref().unwrap_or(family_name);
            let inst_slug: String = inst
                .name
                .chars()
                .filter(|ch| ch.is_ascii_alphanumeric())
                .collect();
            ds.instances.push(Instance {
                familyname: Some(inst_family.to_owned()),
                stylename: Some(inst.name.clone()),
                name: Some(format!("{inst_family} {}", inst.name)),
                filename: Some(format!(
                    "instance_ufos/{}-{inst_slug}.ufo",
                    sanitize_filename(inst_family)
                )),
                location: design_dimensions(&loc),
                ..Default::default()
            });
        }
    }

    if let Some(stat_spec) = stat {
        for av in &stat_spec.axis_values {
            if av.axis.is_none() && !av.location.is_empty() {
                let location = av
                    .location
                    .iter()
                    .map(|(tag, &val)| {
                        let ax_name = axes_doc
                            .and_then(|axes| axes.axis(tag))
                            .map_or(tag.as_str(), |ax| ax.name.as_str());
                        Dimension {
                            name: ax_name.to_owned(),
                            uservalue: Some(clean_f64(val)),
                            ..Default::default()
                        }
                    })
                    .collect();
                ds.location_labels.push(LocationLabel {
                    name: av.name.clone(),
                    elidable: av.elidable,
                    older_sibling: av.older_sibling,
                    location,
                    ..Default::default()
                });
            }
        }
    }

    if !variant_rules.is_empty() {
        let mut rules = Vec::with_capacity(variant_rules.len());
        for (rule_name, base_glyph, alt_glyph, when) in variant_rules {
            let conditions: Vec<Condition> = when
                .iter()
                .map(|(tag, &[min, max])| {
                    let (ax_name, d_min, d_max) =
                        if let Some(ax) = axes_doc.and_then(|axes| axes.axis(tag)) {
                            (
                                ax.name.clone(),
                                clean_f64(ax.user_to_design(min)),
                                clean_f64(ax.user_to_design(max)),
                            )
                        } else {
                            (tag.clone(), clean_f64(min), clean_f64(max))
                        };
                    Condition {
                        name: ax_name,
                        minimum: Some(d_min),
                        maximum: Some(d_max),
                    }
                })
                .collect();
            let base_name = norad::Name::new(base_glyph)
                .map_err(|error| format!("invalid rule glyph name {base_glyph:?}: {error}"))?;
            let alt_name = norad::Name::new(alt_glyph)
                .map_err(|error| format!("invalid rule glyph name {alt_glyph:?}: {error}"))?;
            rules.push(Rule {
                name: Some(rule_name.clone()),
                condition_sets: vec![ConditionSet { conditions }],
                substitutions: vec![Substitution {
                    name: base_name,
                    with: alt_name,
                }],
            });
        }
        ds.rules = Rules {
            processing: RuleProcessing::First,
            rules,
        };
    }

    if !ps_names.is_empty() {
        let mut ps_dict = plist::Dictionary::new();
        for (k, v) in ps_names {
            ps_dict.insert(k.clone(), plist::Value::String(v.clone()));
        }
        let mut ufo_lib = plist::Dictionary::new();
        ufo_lib.insert(
            "public.postscriptNames".into(),
            plist::Value::Dictionary(ps_dict),
        );
        ds.lib
            .insert("UFO.lib".into(), plist::Value::Dictionary(ufo_lib));
    }
    if !skip_export.is_empty() {
        ds.lib.insert(
            "public.skipExportGlyphs".into(),
            plist::Value::Array(
                skip_export
                    .iter()
                    .map(|name| plist::Value::String(name.clone()))
                    .collect(),
            ),
        );
    }
    if !bridged.bookmarks.is_empty() {
        write_bookmarks_to_lib(&mut ds.lib, &bridged.bookmarks);
    }
    if !bridged.specimens.is_empty() {
        write_specimens_to_lib(&mut ds.lib, &bridged.specimens);
    }
    if bridged.default_stroke.is_some() {
        DefaultStrokeSpec::write_to_lib(bridged.default_stroke.as_ref(), &mut ds.lib);
    }

    Ok(ds)
}

fn is_sparse_sample(
    sample: &lilufo::model::glyph::Sample,
    axes: Option<&AxesDocument>,
    filled_key: &[(String, i64)],
) -> bool {
    let is_delta_only = sample.deltas.is_some()
        && sample.contours.is_empty()
        && sample.width.is_none()
        && sample.v_advance.is_none()
        && sample.anchors.is_empty()
        && sample.components.is_empty();
    if is_delta_only {
        return true;
    }
    if let Some(axes_doc) = axes {
        if let LocationSpec::Bookmark(raw) = &sample.at {
            let bkey = raw.strip_prefix('@').unwrap_or(raw);
            if let Some(bm) = axes_doc.bookmarks.get(bkey) {
                return bm.coverage == BookmarkCoverage::Sparse;
            }
        }
        let mut matched_full = false;
        let mut matched_sparse = false;
        for bm in axes_doc.bookmarks.values() {
            if coord_key(&fill_defaults(Some(axes_doc), &bm.at)) == filled_key {
                match bm.coverage {
                    BookmarkCoverage::Full => matched_full = true,
                    BookmarkCoverage::Sparse => matched_sparse = true,
                }
            }
        }
        if matched_sparse && !matched_full {
            return true;
        }
    }
    false
}

fn title_case_label(raw: &str) -> String {
    let words: Vec<String> = raw
        .split(|ch: char| ch == '_' || ch == '-' || ch.is_whitespace())
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => {
                    let mut out = String::with_capacity(word.len());
                    for ch in first.to_uppercase() {
                        out.push(ch);
                    }
                    out.push_str(chars.as_str());
                    out
                }
                None => String::new(),
            }
        })
        .collect();
    if words.is_empty() {
        raw.to_owned()
    } else {
        words.join(" ")
    }
}

fn bookmark_name_for_loc(axes: Option<&AxesDocument>, loc: &CoordMap) -> Option<String> {
    let axes_doc = axes?;
    let mut base_loc = axes_doc.default_location();
    for ax in &axes_doc.axes {
        if let Some(&v) = loc.get(&ax.tag) {
            base_loc.insert(ax.tag.clone(), v);
        }
    }
    let target_key = coord_key(&base_loc);
    for want_coverage in [BookmarkCoverage::Full, BookmarkCoverage::Sparse] {
        for (bname, bm) in &axes_doc.bookmarks {
            if bm.coverage == want_coverage
                && coord_key(&fill_defaults(Some(axes_doc), &bm.at)) == target_key
            {
                let titled = title_case_label(bname);
                if !titled.is_empty() {
                    return Some(titled);
                }
            }
        }
    }
    None
}

fn unique_master_label(raw: &str, idx: usize, used: &mut BTreeSet<String>) -> String {
    if used.insert(raw.to_ascii_lowercase()) {
        return raw.to_owned();
    }
    let mut candidate = format!("{raw}_{idx}");
    let mut suffix = idx + 1;
    while !used.insert(candidate.to_ascii_lowercase()) {
        candidate = format!("{raw}_{suffix}");
        suffix += 1;
    }
    candidate
}

fn unique_ufo_filename(
    family_slug: &str,
    style_label: &str,
    idx: usize,
    used: &mut BTreeSet<String>,
) -> String {
    let style_slug = sanitize_filename(style_label);
    let mut candidate = format!("{family_slug}-{style_slug}.ufo");
    if used.insert(candidate.to_ascii_lowercase()) {
        return candidate;
    }
    let mut suffix = idx.max(1);
    loop {
        candidate = format!("{family_slug}-{style_slug}_{suffix}.ufo");
        if used.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
        suffix += 1;
    }
}

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "Font".to_owned()
    } else {
        cleaned
    }
}

fn resolve_glyph_order(doc: &lilufo::Document, glyphs: &BTreeMap<String, Glyph>) -> Vec<String> {
    let mut out = Vec::with_capacity(glyphs.len());
    let mut seen = BTreeSet::new();
    for gname in &doc.font.glyph_order {
        if glyphs.contains_key(gname) && seen.insert(gname.clone()) {
            out.push(gname.clone());
        }
    }
    for gname in glyphs.keys() {
        if seen.insert(gname.clone()) {
            out.push(gname.clone());
        }
    }
    out
}

fn merge_horizontal_kerning(tables: &BTreeMap<String, KerningTable>) -> KerningTable {
    let mut out = KerningTable::default();
    for (table_key, table) in tables {
        if !matches!(
            table.direction,
            KerningDirection::Ltr | KerningDirection::Rtl
        ) {
            continue;
        }
        let mut remap_first: BTreeMap<String, String> = BTreeMap::new();
        for (group, members) in &table.groups_first {
            let target_name = match out.groups_first.get(group) {
                Some(existing) if existing != members => {
                    let mut candidate = format!("{table_key}_{group}");
                    let mut n = 1_usize;
                    while out
                        .groups_first
                        .get(&candidate)
                        .is_some_and(|ex| ex != members)
                    {
                        candidate = format!("{table_key}_{group}_{n}");
                        n += 1;
                    }
                    remap_first.insert(group.clone(), candidate.clone());
                    candidate
                }
                _ => group.clone(),
            };
            out.groups_first.insert(target_name, members.clone());
        }
        let mut remap_second: BTreeMap<String, String> = BTreeMap::new();
        for (group, members) in &table.groups_second {
            let target_name = match out.groups_second.get(group) {
                Some(existing) if existing != members => {
                    let mut candidate = format!("{table_key}_{group}");
                    let mut n = 1_usize;
                    while out
                        .groups_second
                        .get(&candidate)
                        .is_some_and(|ex| ex != members)
                    {
                        candidate = format!("{table_key}_{group}_{n}");
                        n += 1;
                    }
                    remap_second.insert(group.clone(), candidate.clone());
                    candidate
                }
                _ => group.clone(),
            };
            out.groups_second.insert(target_name, members.clone());
        }
        let rewrite_side = |side: &str, remap: &BTreeMap<String, String>| -> String {
            if let Some(raw_g) = side.strip_prefix('@')
                && let Some(new_g) = remap.get(raw_g)
            {
                return format!("@{new_g}");
            }
            side.to_owned()
        };
        for pair in &table.pairs {
            out.pairs.push(KerningPair(
                rewrite_side(&pair.0, &remap_first),
                rewrite_side(&pair.1, &remap_second),
                pair.2.clone(),
            ));
        }
    }
    out
}

fn normalize_kern_key(raw: &str, side: u8) -> String {
    if let Some(stripped) = raw.strip_prefix('@') {
        if stripped.starts_with("public.kern") {
            stripped.to_owned()
        } else {
            format!("public.kern{side}.{stripped}")
        }
    } else {
        raw.to_owned()
    }
}

fn render_vertical_kerning_fea(
    axes: Option<&AxesDocument>,
    tables: &BTreeMap<String, KerningTable>,
    user_loc: &CoordMap,
    glyphs: &BTreeMap<String, Glyph>,
) -> Result<String, String> {
    let mut out = String::new();
    for (idx, table) in tables.values().enumerate() {
        if table.direction != KerningDirection::Ttb {
            continue;
        }
        let prefix = format!("lilufo_ttb_{idx}");
        let mut valid_first: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (group, members) in &table.groups_first {
            let kept: Vec<String> = members
                .iter()
                .filter(|member| glyphs.contains_key(*member))
                .cloned()
                .collect();
            if !kept.is_empty() {
                valid_first.insert(group.clone(), kept);
            }
        }
        let mut valid_second: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (group, members) in &table.groups_second {
            let kept: Vec<String> = members
                .iter()
                .filter(|member| glyphs.contains_key(*member))
                .cloned()
                .collect();
            if !kept.is_empty() {
                valid_second.insert(group.clone(), kept);
            }
        }
        let evaluated = evaluate_kerning(axes, table, user_loc)?;
        let side_exists = |side: &str, valid_groups: &BTreeMap<String, Vec<String>>| -> bool {
            if let Some(group) = side.strip_prefix('@') {
                valid_groups.contains_key(group)
            } else {
                glyphs.contains_key(side)
            }
        };
        let mut emit_pairs: BTreeMap<(String, String), i32> = BTreeMap::new();
        for pair in &table.pairs {
            if !side_exists(&pair.0, &valid_first) || !side_exists(&pair.1, &valid_second) {
                continue;
            }
            let is_exception = !(pair.0.starts_with('@') && pair.1.starts_with('@'));
            let has_nonzero_anywhere = pair.2.values().any(|value| value.abs() > 1e-6);
            if !is_exception && !has_nonzero_anywhere {
                continue;
            }
            let key = (pair.0.clone(), pair.1.clone());
            let val = evaluated.get(&key).copied().unwrap_or(0.0).round() as i32;
            emit_pairs.insert(key, val);
        }
        if emit_pairs.is_empty() {
            continue;
        }
        let mut used_first: BTreeSet<&str> = BTreeSet::new();
        let mut used_second: BTreeSet<&str> = BTreeSet::new();
        for (a, b) in emit_pairs.keys() {
            if let Some(group) = a.strip_prefix('@') {
                used_first.insert(group);
            }
            if let Some(group) = b.strip_prefix('@') {
                used_second.insert(group);
            }
        }
        for (group, members) in &valid_first {
            if used_first.contains(group.as_str()) {
                out.push_str(&format!("@{prefix}_1_{group} = [{}];\n", members.join(" ")));
            }
        }
        for (group, members) in &valid_second {
            if used_second.contains(group.as_str()) {
                out.push_str(&format!("@{prefix}_2_{group} = [{}];\n", members.join(" ")));
            }
        }
        let resolve = |side: &str, index: u8| -> String {
            if let Some(group) = side.strip_prefix('@') {
                format!("@{prefix}_{index}_{group}")
            } else {
                side.to_owned()
            }
        };
        out.push_str(&format!("feature vkrn {{\n  lookup {prefix} {{\n"));
        for ((a, b), val) in emit_pairs {
            out.push_str(&format!(
                "    pos {} {} <0 0 0 {val}>;\n",
                resolve(&a, 1),
                resolve(&b, 2)
            ));
        }
        out.push_str(&format!("  }} {prefix};\n}} vkrn;\n"));
    }
    Ok(out)
}

fn fmt_num(value: f64) -> String {
    let clean = clean_f64(value);
    if clean.fract() == 0.0 && clean.abs() < 9.0e15 {
        format!("{}", clean as i64)
    } else {
        let formatted = format!("{clean:.4}");
        formatted
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
}

fn hex_to_ufo_mark_color(raw: &str) -> Option<String> {
    let hex = raw.trim().strip_prefix('#')?;
    if hex.len() != 6 && hex.len() != 8 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    let a = if hex.len() == 8 {
        u8::from_str_radix(&hex[6..8], 16).ok()?
    } else {
        255
    };
    let fmt_c = |v: u8| -> String {
        if v == 0 {
            "0".to_owned()
        } else if v == 255 {
            "1".to_owned()
        } else {
            fmt_num((f64::from(v) / 255.0 * 10_000.0).round() / 10_000.0)
        }
    };
    Some(format!(
        "{},{},{},{}",
        fmt_c(r),
        fmt_c(g),
        fmt_c(b),
        fmt_c(a)
    ))
}

fn resolve_mark_color_rgba(
    glyph: &Glyph,
    axes: Option<&AxesDocument>,
    user_loc: &CoordMap,
) -> Option<String> {
    let target_key = coord_key(&fill_defaults(axes, user_loc));
    for sample in &glyph.samples {
        let Some(sample_mc) = sample.mark_color.as_deref() else {
            continue;
        };
        if let Ok(resolved) = sample.at.resolve(axes)
            && coord_key(&fill_defaults(axes, &resolved)) == target_key
        {
            let trimmed = sample_mc.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
                return None;
            }
            return hex_to_ufo_mark_color(trimmed);
        }
    }
    glyph.mark_color.as_deref().and_then(hex_to_ufo_mark_color)
}
