// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Supply authored vertical metrics that the pinned Babelfont IR adapter omits.
//! Fontc builds the tables from its final glyf bounds and variation model.

use std::collections::HashMap;

use babelfont::{Font, LayerType, MetricType};
use fontdrasil::{
    coords::{DesignLocation, NormalizedLocation},
    orchestration::{Access, Work},
    types::GlyphName,
};
use fontir::{
    error::Error,
    ir::{GlobalMetric, GlobalMetricsBuilder},
    orchestration::{Context, IrWork, WorkId},
};

const HEADER_METRICS: [(MetricType, GlobalMetric); 3] = [
    (MetricType::VheaAscender, GlobalMetric::VheaAscender),
    (MetricType::VheaDescender, GlobalMetric::VheaDescender),
    (MetricType::VheaLineGap, GlobalMetric::VheaLineGap),
];

#[derive(Clone, Copy, Debug)]
struct GlyphMetrics {
    height: Option<f64>,
    origin: Option<f64>,
}

#[derive(Default)]
pub(super) struct SourceMetrics {
    glyphs: HashMap<GlyphName, Vec<(DesignLocation, GlyphMetrics)>>,
    masters: Vec<(DesignLocation, [Option<i32>; 3])>,
}

impl SourceMetrics {
    pub(super) fn capture(font: &Font) -> Self {
        let master_locations = font
            .masters
            .iter()
            .map(|master| (master.id.as_str(), &master.location))
            .collect::<HashMap<_, _>>();
        let glyphs = font
            .glyphs
            .iter()
            .filter_map(|glyph| {
                let layers = glyph
                    .layers
                    .iter()
                    .filter_map(|layer| {
                        let location = layer.location.as_ref().or_else(|| match &layer.master {
                            LayerType::DefaultForMaster(id) => {
                                master_locations.get(id.as_str()).copied()
                            }
                            _ => None,
                        })?;
                        let height = layer.vertical_advance.map(f64::from);
                        let origin = layer.vertical_origin.map(f64::from);
                        if height.is_none() && origin.is_none() {
                            return None;
                        }
                        Some((location.clone(), GlyphMetrics { height, origin }))
                    })
                    .collect::<Vec<_>>();
                (!layers.is_empty()).then(|| (GlyphName::new(&glyph.name), layers))
            })
            .collect();
        let masters = font
            .masters
            .iter()
            .map(|master| {
                (
                    master.location.clone(),
                    HEADER_METRICS
                        .each_ref()
                        .map(|(source, _)| master.metrics.get(source).copied()),
                )
            })
            .collect();
        Self { glyphs, masters }
    }

    pub(super) fn is_authored(&self) -> bool {
        !self.glyphs.is_empty()
            || self
                .masters
                .iter()
                .any(|(_, values)| values.iter().any(Option::is_some))
    }

    pub(super) fn glyph_work(&self, inner: Box<IrWork>) -> Box<IrWork> {
        let WorkId::Glyph(name) = inner.id() else {
            return inner;
        };
        let Some(layers) = self.glyphs.get(&name) else {
            return inner;
        };
        Box::new(GlyphWork {
            inner,
            name,
            layers: layers.clone(),
        })
    }

    pub(super) fn global_work(&self, inner: Box<IrWork>) -> Box<IrWork> {
        if !self
            .masters
            .iter()
            .any(|(_, values)| values.iter().any(Option::is_some))
        {
            return inner;
        }
        Box::new(GlobalWork {
            inner,
            masters: self.masters.clone(),
        })
    }
}

#[derive(Debug)]
struct GlyphWork {
    inner: Box<IrWork>,
    name: GlyphName,
    layers: Vec<(DesignLocation, GlyphMetrics)>,
}

impl Work<Context, WorkId, Error> for GlyphWork {
    fn id(&self) -> WorkId {
        self.inner.id()
    }

    fn also_completes(&self) -> Vec<WorkId> {
        self.inner.also_completes()
    }

    fn read_access(&self) -> Access<WorkId> {
        self.inner.read_access()
    }

    fn write_access(&self) -> Access<WorkId> {
        self.inner.write_access()
    }

    fn exec(&self, context: &Context) -> Result<(), Error> {
        self.inner.exec(context)?;
        let written = context.copy_for_work(self.write_access(), Access::None);
        let mut glyph = written.get_glyph(self.name.clone()).as_ref().clone();
        let metadata = context.static_metadata.get();
        for (location, metrics) in &self.layers {
            let normalized = location.to_normalized(&metadata.all_source_axes)?;
            if let Some(source) = glyph.sources_mut().get_mut(&normalized) {
                source.height = metrics.height;
                source.vertical_origin = metrics.origin;
            }
        }
        context.glyphs.set(glyph);
        Ok(())
    }
}

#[derive(Debug)]
struct GlobalWork {
    inner: Box<IrWork>,
    masters: Vec<(DesignLocation, [Option<i32>; 3])>,
}

impl Work<Context, WorkId, Error> for GlobalWork {
    fn id(&self) -> WorkId {
        self.inner.id()
    }

    fn also_completes(&self) -> Vec<WorkId> {
        self.inner.also_completes()
    }

    fn read_access(&self) -> Access<WorkId> {
        self.inner.read_access()
    }

    fn write_access(&self) -> Access<WorkId> {
        self.inner.write_access()
    }

    fn exec(&self, context: &Context) -> Result<(), Error> {
        self.inner.exec(context)?;
        let written = context.copy_for_work(self.write_access(), Access::None);
        let original = written.global_metrics.get();
        let metadata = context.static_metadata.get();
        let mut builder = GlobalMetricsBuilder::new();
        let mut overridden = Vec::new();
        for (index, (_, metric)) in HEADER_METRICS.iter().enumerate() {
            if self
                .masters
                .iter()
                .any(|(_, values)| values[index].is_some())
            {
                overridden.push(*metric);
                for (location, values) in &self.masters {
                    let position = location.to_normalized(&metadata.all_source_axes)?;
                    let value = values[index]
                        .map_or_else(|| original.get(*metric, &position).into_inner(), f64::from);
                    builder.set(*metric, position, value);
                }
            }
        }
        // Preserve the original source locations for unrelated, possibly sparse metrics.
        for (&metric, deltas) in original.iter() {
            if overridden.contains(&metric) {
                continue;
            }
            for (region, _) in deltas {
                let position = region
                    .iter()
                    .map(|(tag, tent)| (*tag, tent.peak))
                    .collect::<NormalizedLocation>();
                let value = original.get(metric, &position);
                builder.set(metric, position, value);
            }
        }
        context.global_metrics.set(builder.build(&metadata.axes)?);
        Ok(())
    }
}

pub(super) fn set_layer_metrics(
    layer: &mut babelfont::Layer,
    height: f64,
    origin: Option<f64>,
) -> Result<(), String> {
    // UFO has no separate presence bit for height; Norad supplies 0 for an absent advance.
    if height != 0.0 {
        let value = super::metadata::metric("vertical advance", height)?;
        layer.vertical_advance = Some(f32::from(
            u16::try_from(value).map_err(|_| "vertical advance is outside the OpenType range")?,
        ));
    }
    if let Some(origin) = origin {
        let value = super::metadata::metric("vertical origin", origin)?;
        layer.vertical_origin = Some(f32::from(
            i16::try_from(value).map_err(|_| "vertical origin is outside the OpenType range")?,
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use skrifa::raw::TableProvider as _;

    use crate::font::{compiler::proof, project::Project, var_model::Location, variable::LayerId};

    #[test]
    fn authored_metrics_survive_variable_and_static_compilation() {
        let mut project =
            Project::load(&crate::testing::fonts::designspace()).expect("load proof fixture");
        let sources: Vec<LayerId> = project
            .document_sources()
            .map(|source| source.default_layer())
            .collect();
        for (layer, (advance, origin)) in sources.iter().zip([(900.0, 820.0), (1100.0, 920.0)]) {
            project
                .edit_document_layer("A", layer, |draft| {
                    draft.set_height(advance)?;
                    draft.set_lib_value("public.verticalOrigin".into(), plist::Value::Real(origin));
                    Ok(())
                })
                .unwrap();
            project
                .edit_document_source_metadata(layer.source, |draft| {
                    let mut info = draft.font_info().clone();
                    info.open_type_metrics.typo_ascender = Some(800);
                    info.open_type_metrics.typo_descender = Some(-224);
                    info.open_type_metrics.vhea_ascender = Some(580);
                    info.open_type_metrics.vhea_descender = Some(-440);
                    info.open_type_metrics.vhea_line_gap = Some(80);
                    draft.set_font_info(info);
                    Ok(())
                })
                .unwrap();
        }
        let snapshot = proof::compile(proof::capture(&project).unwrap()).unwrap();
        let variable = snapshot.compiled_font();
        let baked = project.compile_static(&Location::new()).unwrap();
        for (compiled, variable_expected) in [(variable.as_ref(), true), (&baked, false)] {
            let binary = skrifa::FontRef::new(&compiled.bytes).unwrap();
            let header = binary.vhea().unwrap();
            assert_eq!(header.ascender().to_i16(), 580);
            assert_eq!(header.descender().to_i16(), -440);
            assert_eq!(header.line_gap().to_i16(), 80);
            assert_eq!(binary.vvar().is_ok(), variable_expected);

            let font =
                crate::text::shape::ShapingFont::from_bytes((*compiled.bytes).clone()).unwrap();
            let glyphs = font.shape_vertical("A", &[], Some("latn"), None).unwrap();
            assert_eq!(glyphs[0].y_advance, -900.0);
            assert_eq!(glyphs[0].y_offset, -820.0);
        }
        let recipe: proof::CompiledProofRecipe = serde_json::from_value(serde_json::json!({
            "text": "AV",
            "normalized_location": [0.5],
            "features": [],
            "direction": "ttb",
            "script": "latn",
        }))
        .unwrap();
        let positioned = proof::shape_text(&snapshot, &recipe).unwrap();
        assert_eq!(positioned[0].y_advance, -1000.0);
        assert_eq!(positioned[0].y_offset, -870.0);
        assert_eq!(positioned[1].y_advance, -1024.0);
        assert_eq!(positioned[1].y_offset, -800.0);

        let binary = skrifa::FontRef::new(&variable.bytes).unwrap();
        let gvar = binary.gvar().unwrap();
        let glyf = binary.glyf().unwrap();
        let loca = binary.loca(None).unwrap();
        let gid = skrifa::GlyphId::new(u32::from(positioned[0].glyph_id));
        let origin = gvar
            .phantom_point_deltas(
                &glyf,
                &loca,
                &[skrifa::raw::types::F2Dot14::from_f32(0.5)],
                gid,
            )
            .unwrap()
            .unwrap()[2]
            .y;
        assert_eq!(origin.to_i32(), 50);
        assert!(binary.vorg().is_err());
    }
}
