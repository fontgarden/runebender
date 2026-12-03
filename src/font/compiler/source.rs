// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Complete the Babelfont IR source with UFO classes and typed Designspace substitutions.

use std::collections::HashSet;
use std::path::Path;

use babelfont::convertors::fontir::{BabelfontIrSource, CompilationOptions};
use fontdrasil::{coords::NormalizedLocation, orchestration::Work, types::GlyphName};
use fontir::{
    error::{BadSource, Error},
    ir::VariableFeature,
    orchestration::{Context, Flags, IrWork, WorkId},
    source::Source,
};
use write_fonts::tables::gdef::GlyphClassDef;

/// Compiler-only metadata that travels with serialized worker snapshots.
pub(super) const VARIATIONS_KEY: &str = "com.runebender.compiler.featureVariations";

pub(super) struct CompilerSource {
    inner: BabelfontIrSource,
    classes: Vec<(GlyphName, Option<GlyphClassDef>)>,
    variations: Option<VariableFeature>,
}

impl CompilerSource {
    pub(super) fn from_snapshot(
        mut font: babelfont::Font,
        options: CompilationOptions,
    ) -> Result<Self, String> {
        let variations: Option<VariableFeature> = font
            .format_specific
            .remove(VARIATIONS_KEY)
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| error.to_string())?;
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
        Ok(Self {
            inner: BabelfontIrSource::new(font, options),
            classes,
            variations,
        })
    }
}

#[derive(Debug)]
struct MetadataWork {
    inner: Box<IrWork>,
    classes: Vec<(GlyphName, Option<GlyphClassDef>)>,
    variations: Option<VariableFeature>,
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
        if let Some(variations) = &self.variations {
            let mut metadata = produced.static_metadata.get().as_ref().clone();
            metadata.variations = Some(variations.clone());
            context.static_metadata.set(metadata);
        }
        Ok(())
    }
}

impl Source for CompilerSource {
    fn new(path: &Path) -> Result<Self, Error> {
        Err(BadSource::custom(path, "compiler source requires an in-memory snapshot").into())
    }
    fn create_static_metadata_work(&self) -> Result<Box<IrWork>, Error> {
        let inner = self.inner.create_static_metadata_work()?;
        if self.classes.is_empty() && self.variations.is_none() {
            return Ok(inner);
        }
        Ok(Box::new(MetadataWork {
            inner,
            classes: self.classes.clone(),
            variations: self.variations.clone(),
        }))
    }
    fn create_global_metric_work(&self) -> Result<Box<IrWork>, Error> {
        self.inner.create_global_metric_work()
    }
    fn create_glyph_ir_work(&self) -> Result<Vec<Box<IrWork>>, Error> {
        self.inner.create_glyph_ir_work()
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
