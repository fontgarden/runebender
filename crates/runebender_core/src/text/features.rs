// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Mark positioning and standard substitution features written from anchors and glyph names.
//!
//! A font with `top` anchors on its bases and `_top` anchors on its marks has said everything a
//! `mark` lookup needs; `fontmake` and `fontc` write that lookup for it at compile time.
//! The editor shapes a font compiled on the fly from `features.fea` alone, so a mark typed after
//! a base sat on the baseline.
//! This writes the same features, in the same shape as `fontc`'s mark feature writer, so the
//! shaped preview matches the built font:
//!
//! - one `markClass` per mark and anchor name (`_top` puts the mark in `@MC_top`);
//! - `feature mark`, one lookup per standard anchor name, positioning every base that carries the
//!   anchor;
//! - `feature mkmk`, one lookup per standard anchor name, positioning every mark that carries the
//!   anchor as well as an `_anchor`, with a mark filtering set so a stack attaches through its own
//!   class;
//! - `feature abvm` and `feature blwm`, positioning Indic bases and stacked marks that carry
//!   `abvm`/`_abvm` or `blwm`/`_blwm` anchors.
//!
//! A composite with no anchors of its own takes its components' anchors, translated, the way
//! `fontc` propagates them; so `beh-ar`, built from `behDotless-ar` and a dot, still offers
//! `top`.
//!
//! Not written yet: ligature component anchors (`top_1`, `top_2`).
//! A `features.fea` that already defines `mark`, `mkmk`, `abvm` or `blwm` wins, and nothing is
//! added.
//! [`generate_substitution_features`] also builds standard `GSUB` features (`aalt`, `locl`,
//! `vert`, `vrt2`, `case`, `onum`, `lnum`, `tnum`, `pnum`, `smcp`, `sups`, `subs`, `numr`,
//! `dnom`, `frac`, `ss01`..`ss20`, `liga`) from glyph names.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

#[cfg(test)]
use norad::{Font, Glyph};

use crate::font::LayerView;
use crate::font::composites::effective_document_anchors;
use crate::font::project::Project;
use crate::font::variable::SourceId;
use crate::outline::glyph_paths::round_units;

/// The line `features.fea` gets so a compiled font positions marks
/// the same way the editor does.
pub use crate::font::feature_includes::GENERATED_INCLUDE_LINE as INCLUDE_LINE;

/// The file the generated features are written to, beside
/// `features.fea` in the UFO.
pub const GENERATED_FILE: &str = "features.generated.fea";

/// What was written, and how much.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Generated {
    /// The feature text. Empty when the font has no anchors that pair.
    pub fea: String,
    /// Anchor names that got a lookup.
    pub classes: Vec<String>,
    /// Marks in any class.
    pub marks: usize,
    /// Bases positioned in `mark`.
    pub bases: usize,
    /// Marks positioned in `mkmk`.
    pub stacked: usize,
}

impl Generated {
    /// True when there is nothing to add.
    pub fn is_empty(&self) -> bool {
        self.fea.is_empty()
    }
}

/// A glyph's anchors as the features see them: its own, or its
/// components' when it has none of its own, translated by the
/// component offsets. A later component's anchor replaces an earlier
/// one of the same name, so a dot placed on a base hands on its own
/// `bottom`. Attaching anchors (`_top`) never propagate: a composite
/// is not a mark because it holds one.
#[cfg(test)]
pub fn anchors(font: &Font, glyph: &Glyph) -> Vec<(String, f64, f64)> {
    effective_anchors(font, glyph, 0)
}

#[cfg(test)]
fn effective_anchors(font: &Font, glyph: &Glyph, depth: usize) -> Vec<(String, f64, f64)> {
    let own: Vec<(String, f64, f64)> = glyph
        .anchors
        .iter()
        .filter_map(|a| a.name.as_ref().map(|n| (n.to_string(), a.x, a.y)))
        .collect();
    if !own.is_empty() || depth > 8 {
        return own;
    }
    let mut out: Vec<(String, f64, f64)> = Vec::new();
    for component in &glyph.components {
        let Some(base) = font.get_glyph(&component.base) else {
            continue;
        };
        let t = component.transform;
        for (name, x, y) in effective_anchors(font, base, depth + 1) {
            if name.starts_with('_') {
                continue;
            }
            let (px, py) = (
                t.x_scale * x + t.yx_scale * y + t.x_offset,
                t.xy_scale * x + t.y_scale * y + t.y_offset,
            );
            out.retain(|(n, _, _)| *n != name);
            out.push((name, px, py));
        }
    }
    out
}

/// The feature text for a font, deterministic: glyphs and classes in
/// name order, coordinates rounded to units.
#[cfg(test)]
pub fn generate(font: &Font) -> Generated {
    let glyphs = font
        .default_layer()
        .iter()
        .map(|glyph| FeatureGlyph {
            name: glyph.name().to_string(),
            anchors: effective_anchors(font, glyph, 0),
        })
        .collect();
    generate_from_anchors(glyphs)
}

/// Generate mark-positioning features directly from canonical document layers.
///
/// `resolve` selects component bases in the same source/layer context as the input layers.
/// Callers can pass document layers in any order; output remains name-sorted and deterministic.
pub fn generate_document<'a>(
    layers: impl IntoIterator<Item = LayerView<'a>>,
    mut resolve: impl FnMut(&str) -> Option<LayerView<'a>>,
) -> Generated {
    let glyphs = layers
        .into_iter()
        .map(|layer| FeatureGlyph {
            name: layer.glyph_name().to_owned(),
            anchors: effective_document_anchors(layer, &mut resolve)
                .into_iter()
                .map(|(name, point)| (name, point.x, point.y))
                .collect(),
        })
        .collect();
    generate_from_anchors(glyphs)
}

/// Generate mark features from one source's canonical default-layer data.
pub fn generate_project(project: &Project, source: SourceId) -> Option<Generated> {
    let layer = project.document_source(source)?.default_layer();
    Some(generate_document(
        project
            .glyph_names()
            .filter_map(|name| project.document_layer(name, &layer)),
        |name| project.document_layer(name, &layer),
    ))
}

/// Read the effective anchors for one canonical source glyph.
pub fn anchors_project(
    project: &Project,
    source: SourceId,
    glyph: &str,
) -> Option<Vec<(String, f64, f64)>> {
    let layer = project.document_source(source)?.default_layer();
    let glyph = project.document_layer(glyph, &layer)?;
    Some(
        effective_document_anchors(glyph, |name| project.document_layer(name, &layer))
            .into_iter()
            .map(|(name, point)| (name, point.x, point.y))
            .collect(),
    )
}

#[derive(Debug)]
struct FeatureGlyph {
    name: String,
    anchors: Vec<(String, f64, f64)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MarkFeatureKind {
    Standard,
    AboveBase,
    BelowBase,
}

fn mark_feature_kind(class: &str) -> MarkFeatureKind {
    if class == "abvm" || class.starts_with("abvm_") {
        MarkFeatureKind::AboveBase
    } else if class == "blwm" || class.starts_with("blwm_") {
        MarkFeatureKind::BelowBase
    } else {
        MarkFeatureKind::Standard
    }
}

fn generate_from_anchors(mut glyphs: Vec<FeatureGlyph>) -> Generated {
    // Per anchor name: the marks that attach by it, with their
    // `_name` anchor, and the bases and marks that offer it.
    let mut attach: BTreeMap<String, BTreeMap<String, (i64, i64)>> = BTreeMap::new();
    let mut offer_base: BTreeMap<String, BTreeMap<String, (i64, i64)>> = BTreeMap::new();
    let mut offer_mark: BTreeMap<String, BTreeMap<String, (i64, i64)>> = BTreeMap::new();
    let mut is_mark: BTreeSet<String> = BTreeSet::new();
    let round = |v: f64| round_units(v);

    glyphs.sort_by(|a, b| a.name.cmp(&b.name));
    for glyph in &glyphs {
        if glyph
            .anchors
            .iter()
            .any(|(name, _, _)| name.starts_with('_'))
        {
            is_mark.insert(glyph.name.clone());
        }
    }
    for glyph in &glyphs {
        let name = glyph.name.clone();
        for (anchor, x, y) in &glyph.anchors {
            let at = (round(*x), round(*y));
            if let Some(class) = anchor.strip_prefix('_') {
                if class.is_empty() {
                    continue;
                }
                attach
                    .entry(class.to_string())
                    .or_default()
                    .insert(name.clone(), at);
            } else if is_mark.contains(&name) {
                offer_mark
                    .entry(anchor.clone())
                    .or_default()
                    .insert(name.clone(), at);
            } else {
                offer_base
                    .entry(anchor.clone())
                    .or_default()
                    .insert(name.clone(), at);
            }
        }
    }

    let mut classes = Vec::new();
    let mut mark_lines = String::new();
    let mut base_lookups = String::new();
    let mut mark_lookups = String::new();
    let mut abvm_lookups = String::new();
    let mut blwm_lookups = String::new();
    let mut filter_sets = String::new();
    let mut marks_seen: BTreeSet<String> = BTreeSet::new();
    let mut bases = 0;
    let mut stacked = 0;
    for (class, marks) in &attach {
        let base_side = offer_base.get(class);
        let mark_side = offer_mark.get(class);
        if base_side.is_none() && mark_side.is_none() {
            continue;
        }
        let kind = mark_feature_kind(class);
        let prefix = match kind {
            MarkFeatureKind::Standard => "",
            MarkFeatureKind::AboveBase => "abvm_",
            MarkFeatureKind::BelowBase => "blwm_",
        };
        classes.push(class.clone());
        for (mark, (x, y)) in marks {
            writeln!(mark_lines, "markClass {mark} <anchor {x} {y}> @MC_{class};")
                .expect("writing to a String cannot fail");
            marks_seen.insert(mark.clone());
        }
        if let Some(bases_here) = base_side {
            let out = match kind {
                MarkFeatureKind::Standard => &mut base_lookups,
                MarkFeatureKind::AboveBase => &mut abvm_lookups,
                MarkFeatureKind::BelowBase => &mut blwm_lookups,
            };
            writeln!(out, "    lookup {prefix}mark2base_{class} {{")
                .expect("writing to a String cannot fail");
            for (base, (x, y)) in bases_here {
                writeln!(
                    out,
                    "        pos base {base} <anchor {x} {y}> mark @MC_{class};"
                )
                .expect("writing to a String cannot fail");
                bases += 1;
            }
            writeln!(out, "    }} {prefix}mark2base_{class};")
                .expect("writing to a String cannot fail");
        }
        if let Some(marks_here) = mark_side {
            // The filtering set is every mark in play for this class:
            // the ones that attach and the ones that carry the anchor,
            // so a stack skips nothing of its own and everything else.
            let mut set: BTreeSet<&str> = marks.keys().map(String::as_str).collect();
            set.extend(marks_here.keys().map(String::as_str));
            let names: Vec<&str> = set.into_iter().collect();
            writeln!(
                filter_sets,
                "@MFS_{prefix}mark2mark_{class} = [{}];",
                names.join(" ")
            )
            .expect("writing to a String cannot fail");
            let out = match kind {
                MarkFeatureKind::Standard => &mut mark_lookups,
                MarkFeatureKind::AboveBase => &mut abvm_lookups,
                MarkFeatureKind::BelowBase => &mut blwm_lookups,
            };
            writeln!(out, "    lookup {prefix}mark2mark_{class} {{")
                .expect("writing to a String cannot fail");
            writeln!(
                out,
                "        lookupflag UseMarkFilteringSet @MFS_{prefix}mark2mark_{class};"
            )
            .expect("writing to a String cannot fail");
            for (mark, (x, y)) in marks_here {
                writeln!(
                    out,
                    "        pos mark {mark} <anchor {x} {y}> mark @MC_{class};"
                )
                .expect("writing to a String cannot fail");
                stacked += 1;
            }
            writeln!(out, "    }} {prefix}mark2mark_{class};")
                .expect("writing to a String cannot fail");
        }
    }

    if classes.is_empty() {
        return Generated {
            fea: String::new(),
            classes,
            marks: 0,
            bases: 0,
            stacked: 0,
        };
    }
    let mut fea = String::new();
    fea.push_str("# Written by `runebender features` from the font's anchors.\n");
    fea.push_str("# Edit the anchors, not this file; it is written again on save.\n\n");
    fea.push_str(&mark_lines);
    if !filter_sets.is_empty() {
        fea.push('\n');
        fea.push_str(&filter_sets);
    }
    if !base_lookups.is_empty() {
        fea.push_str("\nfeature mark {\n");
        fea.push_str(&base_lookups);
        fea.push_str("} mark;\n");
    }
    if !mark_lookups.is_empty() {
        fea.push_str("\nfeature mkmk {\n");
        fea.push_str(&mark_lookups);
        fea.push_str("} mkmk;\n");
    }
    if !abvm_lookups.is_empty() {
        fea.push_str("\nfeature abvm {\n");
        fea.push_str(&abvm_lookups);
        fea.push_str("} abvm;\n");
    }
    if !blwm_lookups.is_empty() {
        fea.push_str("\nfeature blwm {\n");
        fea.push_str(&blwm_lookups);
        fea.push_str("} blwm;\n");
    }
    Generated {
        fea,
        classes,
        marks: marks_seen.len(),
        bases,
        stacked,
    }
}

/// Whether feature text already defines a `mark`, `mkmk`, `abvm` or `blwm` feature, outside
/// comments.
pub fn defines_mark_features(fea: &str) -> bool {
    fea.lines().any(|line| {
        let code = line.split('#').next().unwrap_or("");
        let mut words = code.split_whitespace();
        words.next() == Some("feature")
            && matches!(words.next(), Some("mark" | "mkmk" | "abvm" | "blwm"))
    })
}

/// The feature text the editor shapes with: `features.fea` plus the
/// generated features, unless the file defines its own. The include
/// line `--write` adds is dropped, since the text is inlined here and
/// the in-memory compiler follows no includes.
#[cfg(test)]
pub fn with_generated(font: &Font) -> String {
    let own: String = font
        .features
        .lines()
        .filter(|l| l.trim() != INCLUDE_LINE)
        .map(|l| format!("{l}\n"))
        .collect();
    if defines_mark_features(&own) {
        return own;
    }
    let generated = generate(font);
    if generated.is_empty() {
        return own;
    }
    format!("{own}\n{}", generated.fea)
}

/// Combine a canonical feature draft with generated mark positioning.
///
/// The draft remains immutable, and an explicit `mark` or `mkmk` definition still wins.
pub fn with_generated_document<'a>(
    feature_text: &str,
    layers: impl IntoIterator<Item = LayerView<'a>>,
    resolve: impl FnMut(&str) -> Option<LayerView<'a>>,
) -> String {
    let own: String = feature_text
        .lines()
        .filter(|line| line.trim() != INCLUDE_LINE)
        .map(|line| format!("{line}\n"))
        .collect();
    if defines_mark_features(&own) {
        return own;
    }
    let generated = generate_document(layers, resolve);
    if generated.is_empty() {
        return own;
    }
    format!("{own}\n{}", generated.fea)
}

/// Feature text for shaping one canonical source, including generated mark features.
pub fn with_generated_project(project: &Project, source: SourceId) -> Option<String> {
    let layer = project.document_source(source)?.default_layer();
    Some(with_generated_document(
        project.document_feature_text(source)?,
        project
            .glyph_names()
            .filter_map(|name| project.document_layer(name, &layer)),
        |name| project.document_layer(name, &layer),
    ))
}

fn defines_feature(existing_fea: &str, tag: &str) -> bool {
    existing_fea.lines().any(|line| {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        let mut parts = trimmed.split_whitespace();
        parts.next() == Some("feature")
            && parts
                .next()
                .is_some_and(|word| word == tag || word.strip_suffix('{') == Some(tag))
    })
}

fn collect_suffix_rules<'a>(
    names: &BTreeSet<&'a str>,
    suffixes: &[&str],
) -> Vec<(&'a str, &'a str)> {
    let mut rules: Vec<(&'a str, &'a str)> = Vec::new();
    for &glyph in names {
        for &suffix in suffixes {
            if let Some(base) = glyph.strip_suffix(suffix)
                && !base.is_empty()
                && names.contains(base)
            {
                rules.push((base, glyph));
                break;
            }
        }
    }
    rules.sort_unstable();
    rules.dedup_by_key(|(base, _)| *base);
    rules
}

fn emit_single_sub_feature(out: &mut String, tag: &str, rules: &[(&str, &str)]) {
    let _ = writeln!(out, "feature {tag} {{");
    for &(base, target) in rules {
        let _ = writeln!(out, "    sub {base} by {target};");
    }
    let _ = writeln!(out, "}} {tag};\n");
}

fn generate_locl_feature(names: &BTreeSet<&str>) -> Option<(String, bool)> {
    let mut body = String::new();
    let mut has_single_sub = false;

    // Romanian and Moldovan: cedilla to comma accent.
    let rom_pairs: &[(&str, &str)] = &[
        ("Scedilla", "Scommaaccent"),
        ("scedilla", "scommaaccent"),
        ("Tcedilla", "Tcommaaccent"),
        ("tcedilla", "tcommaaccent"),
    ];
    let rom_rules: Vec<(&str, &str)> = rom_pairs
        .iter()
        .copied()
        .filter(|&(src, dst)| names.contains(src) && names.contains(dst))
        .collect();
    if !rom_rules.is_empty() {
        has_single_sub = true;
        let _ = writeln!(body, "    language ROM;");
        let _ = writeln!(body, "    lookup locl_latn_ROM {{");
        for (src, dst) in rom_rules {
            let _ = writeln!(body, "        sub {src} by {dst};");
        }
        let _ = writeln!(body, "    }} locl_latn_ROM;");
        let _ = writeln!(body, "    language MOL;");
        let _ = writeln!(body, "    lookup locl_latn_ROM;");
    }

    // Turkish and Azeri: dotted lowercase i.
    let trk_target = if !names.contains("i") {
        None
    } else if names.contains("i.loclTRK") {
        Some("i.loclTRK")
    } else if names.contains("idotaccent") {
        Some("idotaccent")
    } else {
        None
    };
    if let Some(target) = trk_target {
        has_single_sub = true;
        let _ = writeln!(body, "    language TRK;");
        let _ = writeln!(body, "    lookup locl_latn_TRK {{");
        let _ = writeln!(body, "        sub i by {target};");
        let _ = writeln!(body, "    }} locl_latn_TRK;");
        let _ = writeln!(body, "    language AZE;");
        let _ = writeln!(body, "    lookup locl_latn_TRK;");
    }

    // Dutch: acute IJ/ij digraphs and localized variants.
    let mut nld_single: Vec<(&str, &str)> = Vec::new();
    let mut nld_liga: Vec<(&str, &str, &str)> = Vec::new();
    let mut nld_ctx: Vec<String> = Vec::new();
    if names.contains("IJ") && names.contains("IJ.loclNLD") {
        nld_single.push(("IJ", "IJ.loclNLD"));
    }
    if names.contains("ij") && names.contains("ij.loclNLD") {
        nld_single.push(("ij", "ij.loclNLD"));
    }
    let has_upper_nld_liga =
        if names.contains("Iacute") && names.contains("J") && names.contains("Iacute_J.loclNLD") {
            nld_liga.push(("Iacute", "J", "Iacute_J.loclNLD"));
            true
        } else if names.contains("Iacute") && names.contains("J") && names.contains("IJacute") {
            nld_liga.push(("Iacute", "J", "IJacute"));
            true
        } else {
            false
        };
    let has_lower_nld_liga =
        if names.contains("iacute") && names.contains("j") && names.contains("iacute_j.loclNLD") {
            nld_liga.push(("iacute", "j", "iacute_j.loclNLD"));
            true
        } else if names.contains("iacute") && names.contains("j") && names.contains("ijacute") {
            nld_liga.push(("iacute", "j", "ijacute"));
            true
        } else {
            false
        };
    if !has_upper_nld_liga
        && names.contains("Iacute")
        && names.contains("J")
        && names.contains("Jacute")
    {
        nld_ctx.push("sub Iacute J' by Jacute;".to_owned());
    }
    if !has_lower_nld_liga
        && names.contains("iacute")
        && names.contains("j")
        && names.contains("jacute")
    {
        nld_ctx.push("sub iacute j' by jacute;".to_owned());
    }
    if names.contains("idotless")
        && names.contains("acutecomb")
        && names.contains("j")
        && names.contains("jacute")
    {
        nld_ctx.push("sub idotless acutecomb j' by jacute;".to_owned());
    }
    if !nld_single.is_empty() || !nld_liga.is_empty() || !nld_ctx.is_empty() {
        let _ = writeln!(body, "    language NLD;");
        if !nld_single.is_empty() {
            has_single_sub = true;
            let _ = writeln!(body, "    lookup locl_latn_NLD {{");
            for (src, dst) in nld_single {
                let _ = writeln!(body, "        sub {src} by {dst};");
            }
            let _ = writeln!(body, "    }} locl_latn_NLD;");
        }
        if !nld_liga.is_empty() {
            let _ = writeln!(body, "    lookup locl_latn_NLD_liga {{");
            for (first, second, target) in nld_liga {
                let _ = writeln!(body, "        sub {first} {second} by {target};");
            }
            let _ = writeln!(body, "    }} locl_latn_NLD_liga;");
        }
        if !nld_ctx.is_empty() {
            let _ = writeln!(body, "    lookup locl_latn_NLD_ctx {{");
            for rule in nld_ctx {
                let _ = writeln!(body, "        {rule}");
            }
            let _ = writeln!(body, "    }} locl_latn_NLD_ctx;");
        }
    }

    // Catalan: geminated L middle dot.
    let mut cat_single: Vec<(&str, &str)> = Vec::new();
    let mut cat_ctx: Vec<String> = Vec::new();
    if names.contains("Ldot") && names.contains("Ldot.loclCAT") {
        cat_single.push(("Ldot", "Ldot.loclCAT"));
    }
    if names.contains("ldot") && names.contains("ldot.loclCAT") {
        cat_single.push(("ldot", "ldot.loclCAT"));
    }
    if names.contains("periodcentered") && names.contains("periodcentered.loclCAT") {
        if names.contains("L") {
            let target = if names.contains("periodcentered.loclCAT.case") {
                "periodcentered.loclCAT.case"
            } else {
                "periodcentered.loclCAT"
            };
            cat_ctx.push(format!("sub L periodcentered' L by {target};"));
        }
        if names.contains("l") {
            cat_ctx.push("sub l periodcentered' l by periodcentered.loclCAT;".to_owned());
        }
    }
    if !cat_single.is_empty() || !cat_ctx.is_empty() {
        let _ = writeln!(body, "    language CAT;");
        if !cat_single.is_empty() {
            has_single_sub = true;
            let _ = writeln!(body, "    lookup locl_latn_CAT {{");
            for (src, dst) in cat_single {
                let _ = writeln!(body, "        sub {src} by {dst};");
            }
            let _ = writeln!(body, "    }} locl_latn_CAT;");
        }
        if !cat_ctx.is_empty() {
            let _ = writeln!(body, "    lookup locl_latn_CAT_ctx {{");
            for rule in cat_ctx {
                let _ = writeln!(body, "        {rule}");
            }
            let _ = writeln!(body, "    }} locl_latn_CAT_ctx;");
        }
    }

    if body.is_empty() {
        return None;
    }
    let mut block = String::new();
    let _ = writeln!(block, "feature locl {{");
    let _ = writeln!(block, "    script latn;");
    block.push_str(&body);
    let _ = writeln!(block, "}} locl;\n");
    Some((block, has_single_sub))
}

fn generate_frac_feature(
    names: &BTreeSet<&str>,
    numr_rules: &[(&str, &str)],
    dnom_rules: &[(&str, &str)],
) -> Option<String> {
    if !names.contains("fraction") || numr_rules.is_empty() || dnom_rules.is_empty() {
        return None;
    }
    let numr_map: BTreeMap<&str, &str> = numr_rules.iter().copied().collect();
    let mut after_fraction: Vec<&str> = Vec::with_capacity(dnom_rules.len() + 1);
    after_fraction.push("fraction");
    after_fraction.extend(dnom_rules.iter().map(|&(_, dnom)| dnom));
    let context = after_fraction.join(" ");

    let mut out = String::new();
    let _ = writeln!(out, "feature frac {{");
    if names.contains("slash") {
        let _ = writeln!(out, "    lookup frac_slash {{");
        let _ = writeln!(out, "        sub slash by fraction;");
        let _ = writeln!(out, "    }} frac_slash;");
    }
    let _ = writeln!(out, "    lookup frac_numr {{");
    for &(base, numr) in numr_rules {
        let _ = writeln!(out, "        sub {base} by {numr};");
    }
    let _ = writeln!(out, "    }} frac_numr;");
    let _ = writeln!(out, "    lookup frac_dnom {{");
    for &(base, dnom) in dnom_rules {
        let input = numr_map.get(base).copied().unwrap_or(base);
        let _ = writeln!(out, "        sub [{context}] {input}' by {dnom};");
    }
    let _ = writeln!(out, "    }} frac_dnom;");
    let _ = writeln!(out, "}} frac;\n");
    Some(out)
}

/// Generate standard OpenType `GSUB` features (`aalt`, `locl`, `vert`, `vrt2`, `case`, `onum`,
/// `lnum`, `tnum`, `pnum`, `smcp`, `sups`, `subs`, `numr`, `dnom`, `frac`, `ss01`..`ss20`,
/// `liga`) for any feature tag not already defined in `existing_fea`.
pub fn generate_substitution_features<'a>(
    glyph_names: impl IntoIterator<Item = &'a str>,
    existing_fea: &str,
) -> String {
    let names: BTreeSet<&str> = glyph_names.into_iter().collect();
    if names.is_empty() {
        return String::new();
    }

    let mut body = String::new();
    let mut aalt_features: Vec<String> = Vec::new();

    if !defines_feature(existing_fea, "locl")
        && let Some((block, has_single_sub)) = generate_locl_feature(&names)
    {
        body.push_str(&block);
        if has_single_sub {
            aalt_features.push("locl".to_owned());
        }
    }

    let numr_rules = collect_suffix_rules(&names, &[".numr"]);
    let dnom_rules = collect_suffix_rules(&names, &[".dnom"]);
    let suffix_features: &[(&str, &[&str])] = &[
        ("vert", &[".vert"]),
        ("vrt2", &[".vrt2"]),
        ("case", &[".case"]),
        ("onum", &[".osf", ".onum"]),
        ("lnum", &[".lf", ".lnum"]),
        ("tnum", &[".tf", ".tnum"]),
        ("pnum", &[".pf", ".lf", ".pnum"]),
        ("smcp", &[".sc", ".smcp"]),
        ("sups", &[".sups"]),
        ("subs", &[".subs"]),
    ];
    for &(tag, suffixes) in suffix_features {
        if defines_feature(existing_fea, tag) {
            continue;
        }
        let rules = collect_suffix_rules(&names, suffixes);
        if !rules.is_empty() {
            emit_single_sub_feature(&mut body, tag, &rules);
            aalt_features.push(tag.to_owned());
        }
    }
    if !defines_feature(existing_fea, "numr") && !numr_rules.is_empty() {
        emit_single_sub_feature(&mut body, "numr", &numr_rules);
        aalt_features.push("numr".to_owned());
    }
    if !defines_feature(existing_fea, "dnom") && !dnom_rules.is_empty() {
        emit_single_sub_feature(&mut body, "dnom", &dnom_rules);
        aalt_features.push("dnom".to_owned());
    }
    if !defines_feature(existing_fea, "frac")
        && let Some(block) = generate_frac_feature(&names, &numr_rules, &dnom_rules)
    {
        body.push_str(&block);
    }

    for index in 1..=20 {
        let tag = format!("ss{index:02}");
        if defines_feature(existing_fea, &tag) {
            continue;
        }
        let suffix = format!(".{tag}");
        let rules = collect_suffix_rules(&names, &[suffix.as_str()]);
        if !rules.is_empty() {
            emit_single_sub_feature(&mut body, &tag, &rules);
            aalt_features.push(tag);
        }
    }

    if !defines_feature(existing_fea, "liga") {
        let candidates: &[(&[&str], &str)] = &[
            (&["f", "f", "i"], "f_f_i"),
            (&["f", "f", "l"], "f_f_l"),
            (&["f", "f"], "f_f"),
            (&["f", "i"], "f_i"),
            (&["f", "l"], "f_l"),
            (&["f", "i"], "fi"),
            (&["f", "l"], "fl"),
        ];
        let mut seen_inputs: BTreeSet<&[&str]> = BTreeSet::new();
        let mut rules: Vec<(&[&str], &str)> = Vec::new();
        for &(inputs, target) in candidates {
            if names.contains(target)
                && inputs.iter().all(|g| names.contains(g))
                && seen_inputs.insert(inputs)
            {
                rules.push((inputs, target));
            }
        }
        if !rules.is_empty() {
            let _ = writeln!(body, "feature liga {{");
            for (inputs, target) in rules {
                let _ = writeln!(body, "    sub {} by {target};", inputs.join(" "));
            }
            let _ = writeln!(body, "}} liga;\n");
        }
    }

    let mut out = String::new();
    if !aalt_features.is_empty() && !defines_feature(existing_fea, "aalt") {
        let _ = writeln!(out, "feature aalt {{");
        for tag in &aalt_features {
            let _ = writeln!(out, "    feature {tag};");
        }
        let _ = writeln!(out, "}} aalt;\n");
    }
    out.push_str(&body);
    out.trim_end().to_owned()
}

/// Writes `features.generated.fea` into the UFO and, when `include`
/// is set and `features.fea` does not define mark features, adds the
/// include line to `features.fea` (creating it if absent). Returns the
/// file written and whether the include line is now present.
pub fn write(ufo: &Path, generated: &Generated, include: bool) -> Result<(PathBuf, bool), String> {
    let path = ufo.join(GENERATED_FILE);
    std::fs::write(&path, &generated.fea).map_err(|e| format!("{}: {e}", path.display()))?;
    let fea_path = ufo.join("features.fea");
    // Only a missing file is empty: an unreadable one must not be overwritten.
    let existing = match std::fs::read_to_string(&fea_path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("{}: {error}", fea_path.display())),
    };
    let present = existing.lines().any(|l| l.trim() == INCLUDE_LINE);
    if present {
        return Ok((path, true));
    }
    if !include || defines_mark_features(&existing) {
        return Ok((path, false));
    }
    let mut text = existing;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(INCLUDE_LINE);
    text.push('\n');
    std::fs::write(&fea_path, text).map_err(|e| format!("{}: {e}", fea_path.display()))?;
    Ok((path, true))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use norad::{Anchor, Component, Name};

    use crate::font::project::{Project, SourceInput};
    use crate::font::variable::SourceId;

    fn anchor(name: &str, x: f64, y: f64) -> Anchor {
        Anchor::new(x, y, Some(Name::new(name).unwrap()), None, None)
    }

    fn glyph(name: &str, width: f64, anchors: &[(&str, f64, f64)]) -> Glyph {
        let mut g = Glyph::new(name);
        g.width = width;
        for (n, x, y) in anchors {
            g.anchors.push(anchor(n, *x, *y));
        }
        g
    }

    fn font() -> Font {
        let mut font = Font::new();
        let layer = font.default_layer_mut();
        layer.insert_glyph(glyph(
            "a",
            600.0,
            &[("top", 312.0, 576.0), ("bottom", 312.0, 0.0)],
        ));
        layer.insert_glyph(glyph(
            "acutecomb",
            0.0,
            &[("_top", 164.0, 576.0), ("top", 164.0, 864.0)],
        ));
        layer.insert_glyph(glyph("dotbelowcomb", 0.0, &[("_bottom", 100.0, 0.0)]));
        // A composite with no anchors of its own: it takes the base's.
        let mut beh = glyph("beh", 900.0, &[]);
        beh.components.push(Component::new(
            Name::new("a").unwrap(),
            norad::AffineTransform {
                x_offset: 100.0,
                ..Default::default()
            },
            None,
        ));
        layer.insert_glyph(beh);
        // A glyph with no anchors at all.
        layer.insert_glyph(glyph("space", 256.0, &[]));
        font
    }

    #[test]
    fn classes_lookups_and_propagation() {
        let g = generate(&font());
        assert_eq!(g.classes, ["bottom", "top"]);
        assert_eq!(g.marks, 2);
        assert_eq!(g.bases, 4, "a and beh, each on top and bottom");
        assert_eq!(g.stacked, 1, "acutecomb carries top");
        let fea = &g.fea;
        assert!(fea.contains("markClass acutecomb <anchor 164 576> @MC_top;"));
        assert!(fea.contains("pos base a <anchor 312 576> mark @MC_top;"));
        assert!(
            fea.contains("pos base beh <anchor 412 576> mark @MC_top;"),
            "propagated and translated: {fea}"
        );
        assert!(fea.contains("pos mark acutecomb <anchor 164 864> mark @MC_top;"));
        assert!(fea.contains("@MFS_mark2mark_top = [acutecomb];"));
        assert!(!fea.contains("space"));
        // Deterministic: the same font twice is the same text.
        assert_eq!(generate(&font()).fea, g.fea);
    }

    #[test]
    fn canonical_generation_matches_the_legacy_source_projection() {
        let mut font = font();
        font.features = "languagesystem DFLT dflt;\n".into();
        let expected = generate(&font);
        let project = Project::from_source(SourceInput::from_font(
            font,
            PathBuf::from("CanonicalFeatures.ufo"),
        ))
        .expect("valid source fixture");
        let source = SourceId(0);
        let layer = project.document_source(source).unwrap().default_layer();
        let layers = project
            .glyph_names()
            .filter_map(|name| project.document_layer(name, &layer));
        let generated = generate_document(layers, |name| project.document_layer(name, &layer));
        assert_eq!(generated, expected);
        assert_eq!(generate_project(&project, source), Some(expected));
        let combined = with_generated_document(
            "languagesystem DFLT dflt;\n",
            project
                .glyph_names()
                .filter_map(|name| project.document_layer(name, &layer)),
            |name| project.document_layer(name, &layer),
        );
        assert!(combined.starts_with("languagesystem DFLT dflt;\n\n"));
        assert!(combined.contains("feature mark {"));
        assert_eq!(with_generated_project(&project, source), Some(combined));
    }

    #[test]
    fn a_file_with_its_own_mark_feature_wins() {
        let mut f = font();
        f.features = "languagesystem DFLT dflt;\nfeature mark {\n} mark;\n".into();
        assert!(defines_mark_features(&f.features));
        assert_eq!(with_generated(&f), f.features);
        f.features = "# feature mark in a comment only\n".into();
        assert!(!defines_mark_features(&f.features));
        assert!(with_generated(&f).contains("feature mark {"));
    }

    #[test]
    fn the_include_line_is_dropped_when_inlining() {
        let mut f = font();
        f.features = format!("languagesystem DFLT dflt;\n{INCLUDE_LINE}\n");
        let text = with_generated(&f);
        assert!(!text.contains(INCLUDE_LINE));
        assert!(text.contains("feature mark {"));
    }

    #[test]
    fn a_font_without_anchors_adds_nothing() {
        let mut f = Font::new();
        f.default_layer_mut().insert_glyph(glyph("a", 600.0, &[]));
        assert!(generate(&f).is_empty());
        assert_eq!(with_generated(&f), String::new());
    }

    #[test]
    fn generates_standard_vertical_case_tabular_smallcaps_and_ligature_features() {
        let glyphs = [
            "a-hira",
            "a-hira.vert",
            "uni300C",
            "uni300C.vert",
            "hyphen",
            "hyphen.case",
            "zero",
            "zero.tf",
            "a",
            "a.sc",
            "f",
            "i",
            "l",
            "f_i",
            "f_f_i",
        ];
        let fea = generate_substitution_features(glyphs, "");
        assert!(fea.contains(
            "feature vert {\n    sub a-hira by a-hira.vert;\n    sub uni300C by uni300C.vert;\n} vert;"
        ));
        assert!(fea.contains("feature case {\n    sub hyphen by hyphen.case;\n} case;"));
        assert!(fea.contains("feature tnum {\n    sub zero by zero.tf;\n} tnum;"));
        assert!(fea.contains("feature smcp {\n    sub a by a.sc;\n} smcp;"));
        assert!(
            fea.contains("feature liga {\n    sub f f i by f_f_i;\n    sub f i by f_i;\n} liga;")
        );

        let existing = "feature vert {\n    sub custom by custom.vert;\n} vert;\n";
        let skipped = generate_substitution_features(glyphs, existing);
        assert!(!skipped.contains("feature vert"));
        assert!(skipped.contains("feature liga"));
    }

    #[test]
    fn generates_localized_forms_for_romanian_turkish_dutch_and_catalan() {
        let glyphs = [
            "Scedilla",
            "Scommaaccent",
            "scedilla",
            "scommaaccent",
            "Tcedilla",
            "Tcommaaccent",
            "tcedilla",
            "tcommaaccent",
            "i",
            "idotaccent",
            "Iacute",
            "J",
            "Iacute_J.loclNLD",
            "idotless",
            "acutecomb",
            "j",
            "jacute",
            "IJ",
            "IJ.loclNLD",
            "L",
            "l",
            "periodcentered",
            "periodcentered.loclCAT",
            "Ldot",
            "Ldot.loclCAT",
        ];
        let fea = generate_substitution_features(glyphs, "");
        assert!(fea.contains("feature locl {\n    script latn;"));
        assert!(fea.contains("language ROM;\n    lookup locl_latn_ROM {"));
        assert!(fea.contains("sub Scedilla by Scommaaccent;"));
        assert!(fea.contains("sub scedilla by scommaaccent;"));
        assert!(fea.contains("sub Tcedilla by Tcommaaccent;"));
        assert!(fea.contains("sub tcedilla by tcommaaccent;"));
        assert!(fea.contains("language MOL;\n    lookup locl_latn_ROM;"));
        assert!(fea.contains("language TRK;\n    lookup locl_latn_TRK {"));
        assert!(fea.contains("sub i by idotaccent;"));
        assert!(fea.contains("language AZE;\n    lookup locl_latn_TRK;"));
        assert!(fea.contains("language NLD;"));
        assert!(fea.contains("sub IJ by IJ.loclNLD;"));
        assert!(fea.contains("sub Iacute J by Iacute_J.loclNLD;"));
        assert!(fea.contains("sub idotless acutecomb j' by jacute;"));
        assert!(fea.contains("language CAT;"));
        assert!(fea.contains("sub Ldot by Ldot.loclCAT;"));
        assert!(fea.contains("sub L periodcentered' L by periodcentered.loclCAT;"));
        assert!(fea.contains("sub l periodcentered' l by periodcentered.loclCAT;"));
        assert!(fea.contains("feature aalt {\n    feature locl;\n} aalt;"));

        // Explicit `.loclTRK` wins over `idotaccent` when both exist.
        let trk_override = generate_substitution_features(["i", "idotaccent", "i.loclTRK"], "");
        assert!(trk_override.contains("sub i by i.loclTRK;"));
        assert!(!trk_override.contains("sub i by idotaccent;"));
    }

    #[test]
    fn generates_figures_stylistic_sets_fractions_and_aalt() {
        let glyphs = [
            "zero", "zero.osf", "one", "one.onum", "two", "two.lnum", "one.sups", "two.subs",
            "one.numr", "two.numr", "one.dnom", "two.dnom", "slash", "fraction", "a", "a.ss01",
            "g", "g.ss01", "R", "R.ss20",
        ];
        let fea = generate_substitution_features(glyphs, "");
        assert!(fea.contains(
            "feature onum {\n    sub one by one.onum;\n    sub zero by zero.osf;\n} onum;"
        ));
        assert!(fea.contains("feature lnum {\n    sub two by two.lnum;\n} lnum;"));
        assert!(fea.contains("feature sups {\n    sub one by one.sups;\n} sups;"));
        assert!(fea.contains("feature subs {\n    sub two by two.subs;\n} subs;"));
        assert!(fea.contains(
            "feature numr {\n    sub one by one.numr;\n    sub two by two.numr;\n} numr;"
        ));
        assert!(fea.contains(
            "feature dnom {\n    sub one by one.dnom;\n    sub two by two.dnom;\n} dnom;"
        ));
        assert!(fea.contains("feature frac {"));
        assert!(fea.contains("sub slash by fraction;"));
        assert!(fea.contains("sub [fraction one.dnom two.dnom] one.numr' by one.dnom;"));
        assert!(fea.contains("sub [fraction one.dnom two.dnom] two.numr' by two.dnom;"));
        assert!(
            fea.contains("feature ss01 {\n    sub a by a.ss01;\n    sub g by g.ss01;\n} ss01;")
        );
        assert!(fea.contains("feature ss20 {\n    sub R by R.ss20;\n} ss20;"));
        assert!(!fea.contains("feature ss02"));
        assert!(fea.contains("feature aalt {"));
        assert!(fea.contains("    feature onum;"));
        assert!(fea.contains("    feature lnum;"));
        assert!(fea.contains("    feature sups;"));
        assert!(fea.contains("    feature subs;"));
        assert!(fea.contains("    feature numr;"));
        assert!(fea.contains("    feature dnom;"));
        assert!(fea.contains("    feature ss01;"));
        assert!(fea.contains("    feature ss20;"));
        assert!(!fea.contains("    feature frac;"));

        // Without `fraction`, `frac` is omitted while `numr` and `dnom` still generate.
        let no_fraction =
            generate_substitution_features(["one", "one.numr", "one.dnom", "slash"], "");
        assert!(!no_fraction.contains("feature frac"));
        assert!(no_fraction.contains("feature numr"));
        assert!(no_fraction.contains("feature dnom"));

        // Asymmetric `.numr` and `.dnom` sets without `slash` still emit valid `frac` rules.
        let asymmetric =
            generate_substitution_features(["one", "two", "one.numr", "two.dnom", "fraction"], "");
        assert!(asymmetric.contains("feature frac {"));
        assert!(!asymmetric.contains("sub slash by fraction;"));
        assert!(asymmetric.contains("sub [fraction two.dnom] two' by two.dnom;"));
    }

    #[test]
    fn generates_indic_abvm_and_blwm_mark_positioning() {
        let mut f = Font::new();
        let layer = f.default_layer_mut();
        layer.insert_glyph(glyph(
            "ka-deva",
            600.0,
            &[("abvm", 300.0, 680.0), ("blwm", 280.0, -40.0)],
        ));
        layer.insert_glyph(glyph(
            "anusvara-deva",
            0.0,
            &[("_abvm", 0.0, 680.0), ("abvm", 0.0, 820.0)],
        ));
        layer.insert_glyph(glyph("candrabindu-deva", 0.0, &[("_abvm", 0.0, 680.0)]));
        layer.insert_glyph(glyph("uMatra-deva", 0.0, &[("_blwm", 0.0, -40.0)]));

        let g = generate(&f);
        assert_eq!(g.classes, ["abvm", "blwm"]);
        assert_eq!(g.marks, 3);
        assert_eq!(g.bases, 2);
        assert_eq!(g.stacked, 1);
        assert!(
            g.fea
                .contains("markClass anusvara-deva <anchor 0 680> @MC_abvm;")
        );
        assert!(
            g.fea
                .contains("markClass uMatra-deva <anchor 0 -40> @MC_blwm;")
        );
        assert!(g.fea.contains("feature abvm {"));
        assert!(
            g.fea
                .contains("pos base ka-deva <anchor 300 680> mark @MC_abvm;")
        );
        assert!(
            g.fea
                .contains("pos mark anusvara-deva <anchor 0 820> mark @MC_abvm;")
        );
        assert!(g.fea.contains("feature blwm {"));
        assert!(
            g.fea
                .contains("pos base ka-deva <anchor 280 -40> mark @MC_blwm;")
        );
        assert!(!g.fea.contains("feature mark {"));
        assert!(!g.fea.contains("feature mkmk {"));
        assert!(defines_mark_features("feature abvm {\n} abvm;\n"));
        assert!(defines_mark_features("feature blwm {\n} blwm;\n"));
    }

    #[test]
    fn plain_fonts_without_matching_suffixes_emit_no_spurious_features() {
        let plain = [
            "a",
            "b",
            "i",
            "j",
            "L",
            "l",
            "zero",
            "one",
            "slash",
            "idotless",
            "periodcentered",
        ];
        assert_eq!(generate_substitution_features(plain, ""), "");

        // Ligature-only fonts do not emit an empty `aalt` block.
        let liga_only = generate_substitution_features(["f", "i", "f_i"], "");
        assert!(liga_only.contains("feature liga {"));
        assert!(!liga_only.contains("feature aalt"));

        // Existing `aalt` definitions are preserved.
        let existing_aalt = "feature aalt {\n    feature ss01;\n} aalt;\n";
        let with_existing = generate_substitution_features(["a", "a.ss01"], existing_aalt);
        assert!(!with_existing.contains("feature aalt"));
        assert!(with_existing.contains("feature ss01 {"));
    }
}
