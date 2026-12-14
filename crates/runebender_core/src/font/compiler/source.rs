// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Complete the Babelfont IR source with UFO classes, instance names and Designspace substitutions.

use std::collections::HashSet;
use std::sync::mpsc;

use super::metadata::{FONT_INFO_OVERRIDES_KEY, FontInfoOverrides};
use babelfont::convertors::fontir::{BabelfontIrSource, CompilationOptions};
use fontdrasil::{coords::NormalizedLocation, orchestration::Work, types::GlyphName};
use fontir::{
    error::Error,
    ir::VariableFeature,
    orchestration::{Context, Flags, IrWork, WorkId},
    source::Source,
};
use write_fonts::{
    tables::{gdef::GlyphClassDef, os2::SelectionFlags},
    types::NameId,
};

pub(super) fn global_metrics_at(
    font: &babelfont::Font,
    location: &crate::font::var_model::Location,
) -> Result<
    (
        std::sync::Arc<fontir::ir::GlobalMetrics>,
        NormalizedLocation,
    ),
    String,
> {
    let vertical_metrics = super::vertical::SourceMetrics::capture(font);
    let source = BabelfontIrSource::new(font.clone(), CompilationOptions::default());
    let context = Context::new_root(source.compilation_flags());
    for work in [
        source.create_static_metadata_work(),
        source
            .create_global_metric_work()
            .map(|work| vertical_metrics.global_work(work)),
    ] {
        let work = work.map_err(|error| error.to_string())?;
        let local = context.copy_for_work(work.read_access(), work.write_access());
        work.exec(&local).map_err(|error| error.to_string())?;
    }
    let context = context.read_only();
    let position = context
        .static_metadata
        .get()
        .all_source_axes
        .iter()
        .map(|axis| {
            let value = location.get(&axis.name).copied().unwrap_or_default();
            (axis.tag, fontdrasil::coords::NormalizedCoord::new(value))
        })
        .collect();
    Ok((context.global_metrics.get(), position))
}

/// Compiler-only metadata that travels with serialized worker snapshots.
pub(super) const VARIATIONS_KEY: &str = "com.runebender.compiler.featureVariations";
pub(super) const STATIC_RULES_KEY: &str = "com.runebender.compiler.staticRules";
pub(super) const INSTANCE_STYLE_KEY: &str = "com.runebender.compiler.instanceStyle";

pub(super) fn materialize_static_rules(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use skrifa::raw::{FontRef, TableProvider as _};
    use write_fonts::{FontBuilder, from_obj::ToOwnedTable as _, tables::gsub::Gsub};

    // Let fontc assign lookup numbers and script/language coverage as it does for variable rules.
    // The one unconditional alternate then becomes part of the normal GSUB feature list.
    let font = FontRef::new(bytes).map_err(|error| error.to_string())?;
    let raw = font.gsub().map_err(|error| error.to_string())?;
    let mut gsub: Gsub = raw.to_owned_table();
    let variations = std::mem::take(&mut gsub.feature_variations)
        .into_inner()
        .ok_or("compiled static rules are missing")?;
    let [record] = variations.feature_variation_records.as_slice() else {
        return Err("expected exactly one unconditional static Designspace rule".into());
    };
    if record
        .condition_set
        .as_ref()
        .is_some_and(|set| !set.conditions.is_empty())
    {
        return Err("compiled static Designspace rule still has conditions".into());
    }
    let table = record
        .feature_table_substitution
        .as_ref()
        .ok_or("compiled static rule has no alternate features")?;
    let feature_list = gsub
        .feature_list
        .as_mut()
        .ok_or("compiled static rule is missing a GSUB feature list")?;
    for replacement in &table.substitutions {
        let feature = feature_list
            .feature_records
            .get_mut(usize::from(replacement.feature_index))
            .ok_or("compiled static rule references a missing feature")?;
        feature.feature = replacement.alternate_feature.as_ref().clone().into();
    }
    let mut builder = FontBuilder::new();
    builder
        .add_table(&gsub)
        .map_err(|error| error.to_string())?;
    builder.copy_missing_tables(font);
    Ok(builder.build())
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub(super) struct InstanceStyle {
    pub(super) family_suffix: String,
    pub(super) linked_family: Option<String>,
    pub(super) linked_style: String,
    pub(super) typographic_style: String,
    pub(super) weight: Option<u16>,
    pub(super) width: Option<u16>,
    pub(super) selection: u16,
}

type GlyphOrderOutput = fontir::orchestration::ContextItem<WorkId, fontir::ir::GlyphOrder>;

pub(super) const CONFIGURED_FAMILY_KEY: &str = "com.runebender.compiler.configuredFamily";

pub(super) struct CompilerSource {
    inner: BabelfontIrSource,
    classes: Vec<(GlyphName, Option<GlyphClassDef>)>,
    variations: Option<VariableFeature>,
    instance_style: Option<(String, InstanceStyle)>,
    configured_family: Option<(String, String)>,
    font_info: Option<FontInfoOverrides>,
    stat_plan: Option<super::stat::StatPlan>,
    selection: Option<u16>,
    vertical_metrics: super::vertical::SourceMetrics,
    glyph_order_output: Option<mpsc::Sender<GlyphOrderOutput>>,
}

impl CompilerSource {
    /// Retain only the final glyph-order output for VARC to read after fontc finishes.
    pub(super) fn capture_glyph_order(&mut self) -> mpsc::Receiver<GlyphOrderOutput> {
        let (send, receive) = mpsc::channel();
        self.glyph_order_output = Some(send);
        receive
    }

    pub(super) fn from_snapshot(
        mut font: babelfont::Font,
        options: CompilationOptions,
    ) -> Result<Self, String> {
        let configured_family =
            font.format_specific
                .remove(CONFIGURED_FAMILY_KEY)
                .and_then(|value| {
                    let family = value.as_str()?;
                    let style = font.default_master()?.name.get_default()?;
                    Some((family.to_owned(), style.clone()))
                });
        let variations: Option<VariableFeature> = font
            .format_specific
            .remove(VARIATIONS_KEY)
            .or_else(|| font.format_specific.remove(STATIC_RULES_KEY))
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| error.to_string())?;
        let font_info = font
            .format_specific
            .remove(FONT_INFO_OVERRIDES_KEY)
            .map(serde_json::from_value::<FontInfoOverrides>)
            .transpose()
            .map_err(|error| error.to_string())?;
        let stat_plan = font
            .format_specific
            .remove(super::stat::STAT_PLAN_KEY)
            .map(serde_json::from_value::<super::stat::StatPlan>)
            .transpose()
            .map_err(|error| error.to_string())?;
        let instance_style = font
            .format_specific
            .remove(INSTANCE_STYLE_KEY)
            .map(serde_json::from_value::<InstanceStyle>)
            .transpose()
            .map_err(|error| error.to_string())?
            .map(|style| {
                let family = font.names.family_name.get_default();
                (family.cloned().unwrap_or_default(), style)
            });
        if let Some(variations) = &variations {
            let names: HashSet<_> = font
                .glyphs
                .iter()
                .map(|glyph| glyph.name.as_str())
                .collect();
            for rule in &variations.rules {
                for sub in &rule.substitutions {
                    for name in [&sub.replace, &sub.with] {
                        if !names.contains(name.as_str()) {
                            return Err(format!(
                                "unknown exported glyph {name} in Designspace rule"
                            ));
                        }
                    }
                }
                for condition in rule.conditions.iter().flatten() {
                    if !font.axes.iter().any(|axis| axis.tag == condition.axis) {
                        return Err(format!(
                            "unknown axis {} in Designspace rule",
                            condition.axis
                        ));
                    }
                }
            }
        }
        let classes = font
            .glyphs
            .iter()
            .filter_map(|glyph| {
                let babelfont::GlyphCategory::Custom(category) = &glyph.category else {
                    return None;
                };
                let class = match category.as_str() {
                    "component" => Some(GlyphClassDef::Component),
                    "unassigned" => None,
                    _ => return None,
                };
                Some((GlyphName::new(&glyph.name), class))
            })
            .collect();
        let vertical_metrics = super::vertical::SourceMetrics::capture(&font);
        Ok(Self {
            selection: font.custom_ot_values.os2_fs_selection,
            inner: BabelfontIrSource::new(font, options),
            classes,
            variations,
            instance_style,
            configured_family,
            font_info,
            stat_plan,
            vertical_metrics,
            glyph_order_output: None,
        })
    }
}

#[derive(Debug)]
struct MetadataWork {
    inner: Box<IrWork>,
    classes: Vec<(GlyphName, Option<GlyphClassDef>)>,
    variations: Option<VariableFeature>,
    instance_style: Option<(String, InstanceStyle)>,
    configured_family: Option<(String, String)>,
    font_info: Option<FontInfoOverrides>,
    stat_plan: Option<super::stat::StatPlan>,
    selection: Option<u16>,
    build_vertical: bool,
    glyph_order_output: Option<mpsc::Sender<GlyphOrderOutput>>,
}

impl Work<Context, WorkId, Error> for MetadataWork {
    fn id(&self) -> WorkId {
        self.inner.id()
    }
    fn also_completes(&self) -> Vec<WorkId> {
        self.inner.also_completes()
    }
    fn exec(&self, context: &Context) -> Result<(), Error> {
        self.inner.exec(context)?;
        if let Some(output) = &self.glyph_order_output {
            // The order is populated later in compilation, after glyph generation and reordering.
            let _ = output.send(context.read_only().glyph_order);
        }
        // Read back only the outputs of the just-completed synchronous work item.
        let produced = context.copy_for_work(
            self.inner.write_access(),
            fontdrasil::orchestration::Access::None,
        );
        if !self.classes.is_empty() {
            let mut gdef = produced.preliminary_gdef_categories.get().as_ref().clone();
            for (name, class) in &self.classes {
                if let Some(class) = class {
                    gdef.categories.insert(name.clone(), *class);
                } else {
                    gdef.categories.remove(name);
                }
            }
            context.preliminary_gdef_categories.set(gdef);
        }
        if self.variations.is_some()
            || self.instance_style.is_some()
            || self.configured_family.is_some()
            || self.font_info.is_some()
            || self.stat_plan.is_some()
            || self.selection.is_some()
            || self.build_vertical
        {
            let mut metadata = produced.static_metadata.get().as_ref().clone();
            metadata.build_vertical |= self.build_vertical;
            if let Some(variations) = &self.variations {
                metadata.variations = Some(variations.clone());
            }
            if let Some(font_info) = &self.font_info {
                font_info.apply_to(&mut metadata.misc);
                if let Some(vendor) = &font_info.short_vendor {
                    let padded = format!(";{vendor:<4};");
                    for (key, value) in &mut metadata.names {
                        if key.name_id == NameId::UNIQUE_ID {
                            *value = value.replacen(&padded, &format!(";{vendor};"), 1);
                        }
                    }
                }
            }
            // Babelfont infers style bits but omits the authored OS/2 metrics policy.
            if let Some(selection) = self.selection {
                let flag = SelectionFlags::USE_TYPO_METRICS;
                metadata.misc.selection_flags.remove(flag);
                metadata.misc.selection_flags |=
                    SelectionFlags::from_bits_truncate(selection) & flag;
            }
            // Babelfont joins the full master name to the family. Use fontir's
            // style linking for name ID 1, preserving the typographic names.
            if let Some((family, style)) = &self.configured_family {
                let linked = fontir::ir::NameBuilder::style_map_family_name(
                    family,
                    style,
                    metadata.misc.selection_flags,
                );
                metadata
                    .names
                    .insert(fontir::ir::NameKey::new(NameId::FAMILY_NAME), linked);
            }
            if let Some((family, style)) = &self.instance_style {
                let inferred_family = || {
                    [family.as_str(), style.family_suffix.as_str()]
                        .into_iter()
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ")
                };
                let linked_family = style.linked_family.clone().unwrap_or_else(inferred_family);
                let record_typographic =
                    &linked_family != family || style.linked_style != style.typographic_style;
                for (id, name) in [
                    (NameId::FAMILY_NAME, Some(linked_family.as_str())),
                    (NameId::SUBFAMILY_NAME, Some(style.linked_style.as_str())),
                    (
                        NameId::TYPOGRAPHIC_FAMILY_NAME,
                        record_typographic.then_some(family.as_str()),
                    ),
                    (
                        NameId::TYPOGRAPHIC_SUBFAMILY_NAME,
                        record_typographic.then_some(style.typographic_style.as_str()),
                    ),
                ] {
                    metadata.names.retain(|other, _| other.name_id != id);
                    if let Some(name) = name {
                        metadata
                            .names
                            .insert(fontir::ir::NameKey::new(id), name.to_owned());
                    }
                }
                metadata.misc.us_weight_class = style.weight;
                metadata.misc.us_width_class = style.width;
                let style_bits = SelectionFlags::BOLD
                    | SelectionFlags::ITALIC
                    | SelectionFlags::REGULAR
                    | SelectionFlags::OBLIQUE;
                metadata.misc.selection_flags.remove(style_bits);
                metadata.misc.selection_flags |=
                    SelectionFlags::from_bits_truncate(style.selection);
            }
            if let Some(stat_plan) = &self.stat_plan {
                super::stat::apply_to_metadata(stat_plan, &mut metadata)?;
            }
            context.static_metadata.set(metadata);
        }
        Ok(())
    }
}

impl Source for CompilerSource {
    fn create_static_metadata_work(&self) -> Result<Box<IrWork>, Error> {
        let inner = self.inner.create_static_metadata_work()?;
        let build_vertical = self.vertical_metrics.is_authored();
        if self.classes.is_empty()
            && self.variations.is_none()
            && self.instance_style.is_none()
            && self.configured_family.is_none()
            && self.font_info.is_none()
            && self.stat_plan.is_none()
            && self.selection.is_none()
            && self.glyph_order_output.is_none()
            && !build_vertical
        {
            return Ok(inner);
        }
        Ok(Box::new(MetadataWork {
            inner,
            classes: self.classes.clone(),
            variations: self.variations.clone(),
            instance_style: self.instance_style.clone(),
            configured_family: self.configured_family.clone(),
            font_info: self.font_info.clone(),
            stat_plan: self.stat_plan.clone(),
            selection: self.selection,
            build_vertical,
            glyph_order_output: self.glyph_order_output.clone(),
        }))
    }
    fn create_global_metric_work(&self) -> Result<Box<IrWork>, Error> {
        self.inner
            .create_global_metric_work()
            .map(|work| self.vertical_metrics.global_work(work))
    }
    fn create_glyph_ir_work(&self) -> Result<Vec<Box<IrWork>>, Error> {
        self.inner.create_glyph_ir_work().map(|work| {
            work.into_iter()
                .map(|item| self.vertical_metrics.glyph_work(item))
                .collect()
        })
    }
    fn create_feature_ir_work(&self) -> Result<Box<IrWork>, Error> {
        self.inner.create_feature_ir_work()
    }
    fn create_kerning_locations_ir_work(&self) -> Result<Box<IrWork>, Error> {
        self.inner.create_kerning_locations_ir_work()
    }
    fn create_kerning_instance_ir_work(
        &self,
        at: NormalizedLocation,
    ) -> Result<Box<IrWork>, Error> {
        self.inner.create_kerning_instance_ir_work(at)
    }
    fn create_color_palette_work(&self) -> Result<Box<IrWork>, Error> {
        self.inner.create_color_palette_work()
    }
    fn create_color_glyphs_work(&self) -> Result<Box<IrWork>, Error> {
        self.inner.create_color_glyphs_work()
    }
    fn compilation_flags(&self) -> Flags {
        self.inner.compilation_flags()
    }
}
