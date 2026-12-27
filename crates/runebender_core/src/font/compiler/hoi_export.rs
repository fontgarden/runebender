// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Disposable glyph-local HOI samples and directly evaluated static compiler snapshots.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use babelfont::LayerType;
use fontdrasil::coords::{DesignCoord, DesignLocation};

use super::{CompiledFont, metadata, source};
use crate::font::hoi::curvature_bound;
use crate::font::model::designspace::{
    CanonicalAxis, CanonicalDesignspace, CanonicalInstance, CanonicalLocation, CoordinateValue,
    InstanceId,
};
use crate::font::model::kerning::group_fallback;
use crate::font::project::Project;
use crate::font::var_model::{Location, VariationModel, normalize_value};
use crate::font::variable::GlyphLayerAddress;
use crate::font::variable::source_builder::interpolated_source_layer;

/// Limits for the first bounded HOI variable-font sampler.
#[derive(Clone, Copy, Debug)]
pub struct HoiBakeOptions {
    /// Maximum positional error of linear source interpolation, in font units.
    /// This excludes compiler quantization, curve conversion, and axis quantization.
    pub source_tolerance: f64,
    /// Maximum generated glyph layers across the font, at most 4096.
    pub max_generated_layers: u32,
}

impl Default for HoiBakeOptions {
    fn default() -> Self {
        Self {
            source_tolerance: 0.25,
            max_generated_layers: 4096,
        }
    }
}

/// Evidence about disposable sources; not a compiled-outline accuracy certificate.
#[derive(Clone, Debug, Default)]
pub struct HoiBakeReport {
    /// Number of generated glyph-local layers; full-font masters are unchanged.
    pub generated_layers: u32,
    /// Largest analytical positional-error bound before compiler conversion.
    pub source_error_bound: f64,
}

/// A detached source for static export.
///
/// The project used for interpolation stays private so its stripped Designspace cannot be saved.
#[derive(Debug)]
pub struct StaticExportSource {
    project: Project,
    cross_axis: Option<super::cross_axis::CrossAxisResolver>,
}

impl StaticExportSource {
    /// Open a source for read-only static export, including Designspace cross-axis mappings.
    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let (project, locations) = Project::load_for_static_export(path).map_err(String::from)?;
        if locations.is_empty() {
            return Ok(Self::from_project(project));
        }
        let designspace = project
            .document_designspace()
            .ok_or("missing Designspace")?;
        let axes = designspace
            .axes()
            .iter()
            .map(|axis| {
                axis.coordinates
                    .backend()?
                    .try_into()
                    .map_err(|error: babelfont::BabelfontError| error.to_string())
            })
            .collect::<Result<_, String>>()?;
        let cross_axis = super::cross_axis::CrossAxisResolver::new(
            &fontdrasil::types::Axes::new(axes),
            locations,
        )?;
        Ok(Self {
            project,
            cross_axis: Some(cross_axis),
        })
    }

    pub(crate) fn from_project(project: Project) -> Self {
        Self {
            project,
            cross_axis: None,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn is_variable(&self) -> bool {
        self.cross_axis.is_some() || self.project.document_sources().count() > 1
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn instances(&self) -> &[CanonicalInstance] {
        self.project
            .document_designspace()
            .map(CanonicalDesignspace::instances)
            .unwrap_or_default()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn compile_family_source_with_stat(
        &self,
        variable: bool,
        family: Option<&str>,
        stat_override: Option<&super::stat::StatPlan>,
    ) -> Result<CompiledFont, super::CompileError> {
        let compiled =
            self.project
                .compile_family_source_with_stat(variable, family, stat_override)?;
        if variable
            && let Some(resolver) = &self.cross_axis
            && self
                .project
                .document_designspace()
                .is_none_or(|designspace| designspace.cross_axis_mappings().is_empty())
        {
            let bytes = resolver.patch_avar2(compiled.bytes.as_ref().clone())?;
            return CompiledFont::from_bytes(super::stable_modified_timestamp(bytes)?);
        }
        Ok(compiled)
    }

    /// Capture a named instance using its authored style metadata and mapped geometry.
    pub fn named_instance_snapshot(
        &self,
        name: &str,
    ) -> Result<babelfont::Font, super::CompileError> {
        let (designspace, instance) = self.project.resolve_instance_name(name)?;
        self.snapshot_for_instance(designspace, instance)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn named_instance_snapshot_by_id(
        &self,
        id: InstanceId,
    ) -> Result<babelfont::Font, super::CompileError> {
        let designspace = self
            .project
            .document_designspace()
            .ok_or("missing Designspace".to_owned())?;
        let instance = designspace
            .instances()
            .iter()
            .find(|instance| instance.id() == id)
            .ok_or("unknown named instance".to_owned())?;
        self.snapshot_for_instance(designspace, instance)
    }

    fn snapshot_for_instance(
        &self,
        designspace: &CanonicalDesignspace,
        instance: &CanonicalInstance,
    ) -> Result<babelfont::Font, super::CompileError> {
        let remapped = self
            .cross_axis
            .as_ref()
            .map(|mapper| remap_instance_location(designspace, instance, mapper))
            .transpose()?;
        self.project
            .snapshot_for_instance(designspace, instance, remapped)
    }

    /// Capture a static instance from a source-normalized location before cross-axis mapping.
    pub fn static_babelfont_snapshot(
        &self,
        location: &Location,
    ) -> Result<babelfont::Font, String> {
        let Some(mapping) = &self.cross_axis else {
            return self.project.static_babelfont_snapshot(location);
        };
        let designspace = self
            .project
            .document_designspace()
            .ok_or("missing Designspace")?;
        let mapped = remap_normalized_location(designspace, location, mapping)?;
        self.project.static_snapshot_at(&mapped, None)
    }
}

fn remap_instance_location(
    designspace: &CanonicalDesignspace,
    instance: &CanonicalInstance,
    mapper: &super::cross_axis::CrossAxisResolver,
) -> Result<Location, String> {
    validate_static_location(
        &instance.location.to_normalized(designspace.axes())?,
        designspace.axes(),
    )?;
    let user = designspace
        .axes()
        .iter()
        .map(|axis| {
            let tag = axis
                .coordinates
                .tag
                .parse()
                .map_err(|_| "invalid axis tag".to_owned())?;
            Ok((
                tag,
                fontdrasil::coords::UserCoord::new(instance_user_value(instance, axis)),
            ))
        })
        .collect::<Result<_, String>>()?;
    remapped_location(designspace, mapper.remap(&user)?)
}

fn remap_normalized_location(
    designspace: &CanonicalDesignspace,
    location: &Location,
    mapper: &super::cross_axis::CrossAxisResolver,
) -> Result<Location, String> {
    validate_static_location(location, designspace.axes())?;
    let normalized = designspace
        .axes()
        .iter()
        .map(|axis| {
            let tag = axis
                .coordinates
                .tag
                .parse()
                .map_err(|_| "invalid axis tag".to_owned())?;
            let value = location
                .get(&axis.coordinates.name)
                .copied()
                .unwrap_or_default();
            Ok((tag, fontdrasil::coords::NormalizedCoord::new(value)))
        })
        .collect::<Result<_, String>>()?;
    remapped_location(designspace, mapper.remap_normalized(&normalized)?)
}

fn remapped_location(
    designspace: &CanonicalDesignspace,
    normalized: fontdrasil::coords::NormalizedLocation,
) -> Result<Location, String> {
    designspace
        .axes()
        .iter()
        .map(|axis| {
            let tag = axis
                .coordinates
                .tag
                .parse()
                .map_err(|_| "invalid axis tag".to_owned())?;
            let value = normalized.get(tag).unwrap_or_default().to_f64();
            Ok((axis.coordinates.name.clone(), value))
        })
        .collect()
}

fn validate_static_location(location: &Location, axes: &[CanonicalAxis]) -> Result<(), String> {
    if location.iter().any(|(name, value)| {
        !value.is_finite()
            || !(-1.0..=1.0).contains(value)
            || !axes.iter().any(|axis| &axis.coordinates.name == name)
    }) {
        return Err(
            "static snapshot needs known axes and finite normalized coordinates in -1..1".into(),
        );
    }
    Ok(())
}

fn instance_user_value(instance: &CanonicalInstance, axis: &CanonicalAxis) -> f64 {
    match instance
        .location
        .coordinates()
        .iter()
        .find(|(id, _)| *id == axis.id())
    {
        Some((_, CoordinateValue::User(value))) => *value,
        Some((_, CoordinateValue::Design(value))) => axis.coordinates.design_to_user(*value),
        None => axis.coordinates.default,
    }
}

impl Project {
    /// Build a variable compiler snapshot with a bounded, disposable HOI bake.
    ///
    /// Authoring records and source drawings are never modified by this operation.
    pub fn babelfont_snapshot_with_hoi(
        &self,
        options: HoiBakeOptions,
    ) -> Result<(babelfont::Font, HoiBakeReport), super::CompileError> {
        let mut font = self.source_snapshot_with_features(None, true)?;
        self.propagate_component_anchors(&mut font);
        let report = self.bake_hoi_snapshot(&mut font, options)?;
        Ok((font, report))
    }

    pub(super) fn bake_hoi_snapshot(
        &self,
        font: &mut babelfont::Font,
        options: HoiBakeOptions,
    ) -> Result<HoiBakeReport, String> {
        if !options.source_tolerance.is_finite()
            || options.source_tolerance <= 0.0
            || options.max_generated_layers > 4096
        {
            return Err(
                "HOI bake needs a positive finite tolerance and a layer limit at most 4096".into(),
            );
        }
        self.require_evaluable_hoi(None)?;
        let records = self.hoi_trajectories()?;
        let mut report = HoiBakeReport::default();
        if records.is_empty() {
            return Ok(report);
        }
        let glyph_indices: HashMap<_, _> = font
            .glyphs
            .iter()
            .enumerate()
            .map(|(index, glyph)| (glyph.name.clone(), index))
            .collect();
        for (index, record) in records.iter().enumerate() {
            let same_interval = |other: &&crate::font::model::hoi_trajectories::HoiTrajectory| {
                other.glyph == record.glyph
                    && other.axis.tag == record.axis.tag
                    && (other.lower.location - record.lower.location).abs() <= 1e-6
                    && (other.upper.location - record.upper.location).abs() <= 1e-6
            };
            if records[..index].iter().any(|other| same_interval(&other)) {
                continue;
            }
            let bound = records
                .iter()
                .filter(same_interval)
                .map(|other| {
                    let bound = curvature_bound(self.hoi_curve_points(other)?, other.easing);
                    if !bound.is_finite() {
                        return Err("HOI curvature exceeds the finite sampling range".to_owned());
                    }
                    Ok(bound)
                })
                .collect::<Result<Vec<_>, String>>()?
                .into_iter()
                .fold(0.0, f64::max);
            if !bound.is_finite() {
                return Err("HOI curvature exceeds the finite sampling range".into());
            }
            let ds = self.document_designspace().expect("HOI has a Designspace");
            let axis = ds
                .axes()
                .iter()
                .find(|candidate| candidate.coordinates.tag == record.axis.tag)
                .ok_or("HOI axis is missing")?;
            let slices = self.hoi_slices(&record.glyph, axis)?;
            let slice_count = u32::try_from(slices.len().max(1)).unwrap_or(u32::MAX);
            let mut segments = 1_u32;
            while bound / (8.0 * f64::from(segments).powi(2)) > options.source_tolerance {
                segments = segments.checked_mul(2).ok_or("HOI sample limit exceeded")?;
                let needed = segments
                    .saturating_sub(1)
                    .checked_mul(slice_count)
                    .ok_or("HOI sample limit exceeded")?;
                if needed
                    > options
                        .max_generated_layers
                        .saturating_sub(report.generated_layers)
                {
                    return Err(format!(
                        "HOI sample limit exceeded for {}; increase tolerance",
                        record.glyph
                    ));
                }
            }
            report.source_error_bound = report
                .source_error_bound
                .max(bound / (8.0 * f64::from(segments).powi(2)));
            let glyph_index = glyph_indices
                .get(record.glyph.as_str())
                .ok_or("HOI compiler glyph is missing")?;
            let glyph = &mut font.glyphs.0[*glyph_index];
            for (orth_coords, slice_sources) in &slices {
                for step in 1..segments {
                    let design = record.lower.location
                        + (record.upper.location - record.lower.location) * f64::from(step)
                            / f64::from(segments);
                    if slice_sources
                        .iter()
                        .any(|(_, source_design)| (source_design - design).abs() <= 1e-6)
                    {
                        continue;
                    }
                    let mut location = Location::new();
                    let mut design_location = DesignLocation::new();
                    for ds_axis in ds.axes() {
                        let ds_design = if ds_axis.id() == axis.id() {
                            design
                        } else {
                            orth_coords
                                .iter()
                                .find(|(id, _)| *id == ds_axis.id())
                                .map_or_else(|| ds_axis.design_default(), |(_, value)| *value)
                        };
                        let normalized = normalize_value(
                            ds_design,
                            ds_axis.design_minimum(),
                            ds_axis.design_default(),
                            ds_axis.design_maximum(),
                        );
                        location.insert(ds_axis.coordinates.name.clone(), normalized);
                        let ds_tag = babelfont::Tag::new(
                            ds_axis
                                .coordinates
                                .tag
                                .as_bytes()
                                .try_into()
                                .map_err(|_| "invalid HOI axis tag")?,
                        );
                        design_location.insert(ds_tag, DesignCoord::new(ds_design));
                    }
                    let mut layer = self.evaluated_backend_layer(&record.glyph, &location)?;
                    let mut suffix = report.generated_layers;
                    let id = loop {
                        let candidate = format!("runebender-hoi-sample-{suffix}");
                        if !glyph
                            .layers
                            .iter()
                            .any(|layer| layer.id.as_ref() == Some(&candidate))
                        {
                            break candidate;
                        }
                        suffix += 1;
                    };
                    layer.id = Some(id.clone());
                    layer.name = Some(id);
                    layer.master = LayerType::FreeFloating;
                    layer.location = Some(design_location);
                    glyph.layers.push(layer);
                    report.generated_layers += 1;
                }
            }
        }
        Ok(report)
    }

    fn evaluated_backend_layer(
        &self,
        glyph: &str,
        location: &Location,
    ) -> Result<babelfont::Layer, String> {
        let output = self.try_interpolated_layer_at(glyph, location)?;
        let sources = self.glyph_sources(glyph)?;
        let source = sources
            .iter()
            .find(|source| source.location.values().all(|value| value.abs() < 1e-9))
            .ok_or("evaluated glyph has no default source")?;
        let address = GlyphLayerAddress {
            glyph: glyph.to_owned(),
            layer: source.layer.clone(),
        };
        let base = self
            .capture_document_layer(&address)
            .ok_or("evaluated default layer is missing")?;
        let snapshot = interpolated_source_layer(base, &output, address)?;
        let mut layer = snapshot.into_parts().0;
        let vertical = sources
            .iter()
            .map(|source| {
                let view = self
                    .document_layer(glyph, &source.layer)
                    .ok_or("evaluated vertical metrics source is missing")?;
                let info = self
                    .document_font_info(source.layer.source)
                    .ok_or("evaluated vertical metrics font info is missing")?;
                let ascender = info
                    .open_type_metrics
                    .typo_ascender
                    .map_or(info.metrics.ascender.unwrap_or(800.0), f64::from);
                let descender = info
                    .open_type_metrics
                    .typo_descender
                    .map_or(info.metrics.descender.unwrap_or(-200.0), f64::from);
                Ok::<_, String>((view.height(), view.vertical_origin(), ascender, descender))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let has_height = vertical.iter().any(|(height, ..)| *height != 0.0);
        let has_origin = vertical.iter().any(|(_, origin, ..)| origin.is_some());
        if has_height || has_origin {
            let locations = sources
                .iter()
                .map(|source| source.location.clone())
                .collect::<Vec<_>>();
            let values = vertical
                .iter()
                .map(|&(height, origin, ascender, descender)| {
                    vec![
                        if height != 0.0 {
                            height
                        } else {
                            ascender - descender
                        },
                        origin.unwrap_or(ascender),
                    ]
                })
                .collect::<Vec<_>>();
            let metrics = VariationModel::new(&locations)?.interpolate(&values, location)?;
            super::vertical::set_layer_metrics(
                &mut layer,
                if has_height { metrics[0] } else { 0.0 },
                has_origin.then_some(metrics[1]),
            )?;
        }
        Ok(layer)
    }

    /// Build a single-master snapshot using the exact shared evaluator at a normalized location.
    ///
    /// Metrics interpolate across the full sources.
    /// Kerning uses the default source and each other full source that supplies kerning.
    /// Static snapshots keep default-source naming and apply Designspace cross-axis mappings.
    /// It does not use the variable-font sampler.
    pub fn static_babelfont_snapshot(
        &self,
        location: &Location,
    ) -> Result<babelfont::Font, String> {
        if let Some(designspace) = self.document_designspace()
            && let Some(mapping) =
                super::cross_axis::CrossAxisResolver::from_designspace(designspace)?
        {
            let mapped = remap_normalized_location(designspace, location, &mapping)?;
            return self.static_snapshot_at(&mapped, None);
        }
        self.static_snapshot_at(location, None)
    }

    fn static_snapshot_at(
        &self,
        location: &Location,
        authored: Option<&CanonicalLocation>,
    ) -> Result<babelfont::Font, String> {
        self.require_evaluable_hoi(None)?;
        let mut font = self.source_snapshot_with_features(None, false)?;
        if !font.cross_axis_mappings.is_empty() {
            return Err(
                "static snapshots do not yet flatten Designspace cross-axis mappings".into(),
            );
        }
        let axes = self
            .document_designspace()
            .map(|ds| ds.axes())
            .unwrap_or_default();
        validate_static_location(location, axes)?;
        let locations = if let Some(ds) = self.document_designspace() {
            ds.sources()
                .iter()
                .map(|source| source.location.to_normalized(ds.axes()))
                .collect::<Result<Vec<_>, _>>()?
        } else {
            vec![Location::new()]
        };
        let model = VariationModel::new(&locations)?;
        let default = locations
            .iter()
            .position(|loc| loc.values().all(|value| value.abs() < 1e-9))
            .ok_or("static snapshot has no default source")?;
        let mut master = font
            .masters
            .get(default)
            .ok_or("static default master is missing")?
            .clone();
        // Non-interpolable OpenType values are inherited from the default source.
        interpolate_static_metrics(&font, &model, location, &mut master)?;
        interpolate_static_kerning(&font, &locations, default, location, &mut master)?;
        master.location = DesignLocation::default();
        let default_stroke = self.document_default_stroke();
        let mut static_strokes: BTreeMap<
            String,
            BTreeMap<String, Vec<crate::font::model::contour_strokes::ContourStroke>>,
        > = BTreeMap::new();
        for glyph in font.glyphs.0.iter_mut().filter(|glyph| glyph.exported) {
            let mut layer = self.evaluated_backend_layer(&glyph.name, location)?;
            let layer_key = layer
                .id
                .clone()
                .unwrap_or_else(|| format!("static::{}", glyph.name));
            layer.id = Some(layer_key.clone());
            let glyph_sources = self.glyph_sources(&glyph.name)?;
            let stroke_sources: Vec<_> = glyph_sources
                .iter()
                .filter_map(|source| {
                    let view = self.document_layer(&glyph.name, &source.layer)?;
                    let items = view.contour_strokes();
                    (!items.is_empty()).then_some((source.location.clone(), items))
                })
                .collect();
            if !stroke_sources.is_empty() {
                let interpolated = source::interpolate_static_glyph_strokes(
                    &stroke_sources,
                    default_stroke.as_ref(),
                    location,
                )?;
                if !interpolated.is_empty() {
                    static_strokes
                        .entry(glyph.name.to_string())
                        .or_default()
                        .insert(layer_key, interpolated);
                }
            }
            layer.location = None;
            layer.master = LayerType::DefaultForMaster(master.id.clone());
            glyph.layers = vec![layer];
        }
        font.format_specific.remove(source::CONTOUR_STROKES_KEY);
        source::attach_contour_strokes(&mut font, &static_strokes, default_stroke.as_ref())?;
        propagate_static_component_anchors(&mut font);
        font.masters = vec![master];
        if let Some(designspace) = self.document_designspace() {
            metadata::static_rules(designspace, location, authored, &mut font)?;
        }
        font.axes.clear();
        font.instances.clear();
        Ok(font)
    }

    /// Compile a static instance directly from exact evaluated outlines, then convert to OpenType.
    pub fn compile_static(&self, location: &Location) -> Result<CompiledFont, super::CompileError> {
        CompiledFont::export(
            self.static_babelfont_snapshot(location)?,
            super::ExportCompileOptions::default(),
        )
    }

    /// Capture the named instance at its authored location, with its production naming records.
    pub fn named_instance_snapshot(
        &self,
        name: &str,
    ) -> Result<babelfont::Font, super::CompileError> {
        let (designspace, instance) = self.resolve_instance_name(name)?;
        self.snapshot_for_instance(designspace, instance, None)
    }

    fn resolve_instance_name(
        &self,
        name: &str,
    ) -> Result<(&CanonicalDesignspace, &CanonicalInstance), super::CompileError> {
        let designspace = self.document_designspace().ok_or_else(|| {
            super::CompileError::Input("the project has no named instances".into())
        })?;
        let mut matches = designspace.instances().iter().filter(|instance| {
            instance.display_name() == name || instance.name.as_deref() == Some(name)
        });
        let instance = matches
            .next()
            .ok_or_else(|| format!("unknown named instance {name:?}"))?;
        if matches.next().is_some() {
            return Err(format!("ambiguous named instance {name:?}").into());
        }
        Ok((designspace, instance))
    }

    /// Capture a named instance by its stable identity, even when display names repeat.
    pub fn named_instance_snapshot_by_id(
        &self,
        id: InstanceId,
    ) -> Result<babelfont::Font, super::CompileError> {
        let designspace = self.document_designspace().ok_or_else(|| {
            super::CompileError::Input("the project has no named instances".into())
        })?;
        let instance = designspace
            .instances()
            .iter()
            .find(|instance| instance.id() == id)
            .ok_or("unknown named instance".to_owned())?;
        self.snapshot_for_instance(designspace, instance, None)
    }

    fn snapshot_for_instance(
        &self,
        designspace: &CanonicalDesignspace,
        instance: &CanonicalInstance,
        remapped: Option<Location>,
    ) -> Result<babelfont::Font, super::CompileError> {
        let remapped = match remapped {
            Some(location) => Some(location),
            None => super::cross_axis::CrossAxisResolver::from_designspace(designspace)?
                .map(|mapper| remap_instance_location(designspace, instance, &mapper))
                .transpose()?,
        };
        let authored = remapped.is_none().then_some(&instance.location);
        let location =
            remapped.map_or_else(|| instance.location.to_normalized(designspace.axes()), Ok)?;
        let mut font = self.static_snapshot_at(&location, authored)?;
        if let Some(family) = &instance.family_name {
            font.names.family_name = family.as_str().into();
            font.names.typographic_family = family.as_str().into();
        }
        let style = instance
            .style_name
            .as_deref()
            .unwrap_or_else(|| instance.display_name());
        font.names.preferred_subfamily_name = style.into();
        font.names.typographic_subfamily = style.into();
        font.names.full_name = babelfont::I18NDictionary::default();
        font.names.unique_id = babelfont::I18NDictionary::default();
        font.names.postscript_name = instance
            .postscript_name
            .as_deref()
            .map_or_else(babelfont::I18NDictionary::default, Into::into);
        font.masters[0].name = style.into();
        let styling = instance_styling(&font, designspace, instance, style)?;
        font.format_specific.insert(
            source::INSTANCE_STYLE_KEY.into(),
            serde_json::to_value(styling).map_err(|error| error.to_string())?,
        );
        Ok(font)
    }
}

fn interpolate_static_metrics(
    font: &babelfont::Font,
    model: &VariationModel,
    location: &Location,
    instance: &mut babelfont::Master,
) -> Result<(), String> {
    use babelfont::MetricType;
    use fontir::ir::GlobalMetric;

    let keys: std::collections::HashSet<_> = font
        .masters
        .iter()
        .flat_map(|master| master.metrics.keys())
        .collect();
    let sparse = keys.iter().any(|key| {
        **key != MetricType::ItalicAngle
            && font
                .masters
                .iter()
                .any(|source| !source.metrics.contains_key(*key))
    });
    let metrics = sparse
        .then(|| source::global_metrics_at(font, location))
        .transpose()?;
    for key in keys {
        let global = match key {
            MetricType::Ascender => Some(GlobalMetric::Ascender),
            MetricType::Descender => Some(GlobalMetric::Descender),
            MetricType::CapHeight => Some(GlobalMetric::CapHeight),
            MetricType::XHeight => Some(GlobalMetric::XHeight),
            MetricType::HheaAscender => Some(GlobalMetric::HheaAscender),
            MetricType::HheaDescender => Some(GlobalMetric::HheaDescender),
            MetricType::HheaLineGap => Some(GlobalMetric::HheaLineGap),
            MetricType::VheaAscender => Some(GlobalMetric::VheaAscender),
            MetricType::VheaDescender => Some(GlobalMetric::VheaDescender),
            MetricType::VheaLineGap => Some(GlobalMetric::VheaLineGap),
            MetricType::HheaCaretSlopeRise => Some(GlobalMetric::CaretSlopeRise),
            MetricType::HheaCaretSlopeRun => Some(GlobalMetric::CaretSlopeRun),
            MetricType::HheaCaretOffset => Some(GlobalMetric::CaretOffset),
            MetricType::TypoAscender => Some(GlobalMetric::Os2TypoAscender),
            MetricType::TypoDescender => Some(GlobalMetric::Os2TypoDescender),
            MetricType::TypoLineGap => Some(GlobalMetric::Os2TypoLineGap),
            MetricType::WinAscent => Some(GlobalMetric::Os2WinAscent),
            MetricType::WinDescent => Some(GlobalMetric::Os2WinDescent),
            MetricType::SubscriptXSize => Some(GlobalMetric::SubscriptXSize),
            MetricType::SubscriptYSize => Some(GlobalMetric::SubscriptYSize),
            MetricType::SubscriptXOffset => Some(GlobalMetric::SubscriptXOffset),
            MetricType::SubscriptYOffset => Some(GlobalMetric::SubscriptYOffset),
            MetricType::SuperscriptXSize => Some(GlobalMetric::SuperscriptXSize),
            MetricType::SuperscriptYSize => Some(GlobalMetric::SuperscriptYSize),
            MetricType::SuperscriptXOffset => Some(GlobalMetric::SuperscriptXOffset),
            MetricType::SuperscriptYOffset => Some(GlobalMetric::SuperscriptYOffset),
            MetricType::StrikeoutSize => Some(GlobalMetric::StrikeoutSize),
            MetricType::StrikeoutPosition => Some(GlobalMetric::StrikeoutPosition),
            MetricType::UnderlineThickness => Some(GlobalMetric::UnderlineThickness),
            MetricType::UnderlinePosition => Some(GlobalMetric::UnderlinePosition),
            _ => None,
        };
        let value = if font
            .masters
            .iter()
            .all(|source| source.metrics.contains_key(key))
            || *key == MetricType::ItalicAngle
        {
            let values = font
                .masters
                .iter()
                .map(|source| vec![f64::from(source.metrics.get(key).copied().unwrap_or(0))])
                .collect::<Vec<_>>();
            model.interpolate(&values, location)?[0]
        } else if let Some((global, (metrics, position))) = global.zip(metrics.as_ref()) {
            // Reuse variable compilation's metric fallback when some sources omit a value.
            metrics.get(global, position).into_inner()
        } else {
            continue;
        };
        instance
            .metrics
            .insert(key.clone(), metadata::metric(&format!("{key:?}"), value)?);
    }
    Ok(())
}

fn instance_styling(
    font: &babelfont::Font,
    designspace: &CanonicalDesignspace,
    instance: &CanonicalInstance,
    style: &str,
) -> Result<source::InstanceStyle, String> {
    use write_fonts::tables::os2::SelectionFlags;

    let user = |tag| {
        let axis = designspace
            .axes()
            .iter()
            .find(|axis| axis.coordinates.tag == tag)?;
        Some(instance_user_value(instance, axis))
    };
    let mut words = style.split_whitespace().collect::<Vec<_>>();
    let named_italic = words
        .last()
        .is_some_and(|word| word.eq_ignore_ascii_case("italic"));
    if named_italic {
        words.pop();
    }
    let named_bold = words
        .last()
        .is_some_and(|word| word.eq_ignore_ascii_case("bold"))
        && !words.iter().rev().nth(1).is_some_and(|word| {
            ["extra", "ultra", "semi", "demi"]
                .iter()
                .any(|part| word.eq_ignore_ascii_case(part))
        });
    if named_bold
        || words
            .last()
            .is_some_and(|word| word.eq_ignore_ascii_case("regular"))
    {
        words.pop();
    }
    let italic = named_italic
        || user("ital").is_some_and(|value| value >= 0.5)
        || font.masters[0]
            .metrics
            .get(&babelfont::MetricType::ItalicAngle)
            .is_some_and(|angle| *angle != 0);
    let (linked_style, flags) = match instance
        .style_map_style_name
        .as_deref()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("regular") => ("Regular", SelectionFlags::REGULAR),
        Some("bold") => ("Bold", SelectionFlags::BOLD),
        Some("italic") => ("Italic", SelectionFlags::ITALIC),
        Some("bold italic") => ("Bold Italic", SelectionFlags::BOLD | SelectionFlags::ITALIC),
        Some(value) => return Err(format!("invalid named instance style-map style {value:?}")),
        None => match (named_bold, italic) {
            (true, true) => ("Bold Italic", SelectionFlags::BOLD | SelectionFlags::ITALIC),
            (true, false) => ("Bold", SelectionFlags::BOLD),
            (false, true) => ("Italic", SelectionFlags::ITALIC),
            (false, false) => ("Regular", SelectionFlags::REGULAR),
        },
    };
    let weight = if let Some(value) = user("wght") {
        let value = value.round();
        if !(1.0..=1000.0).contains(&value) {
            return Err(format!(
                "named instance weight {value} is outside OpenType range 1..1000"
            ));
        }
        Some(
            u16::try_from(metadata::metric("named instance weight", value)?)
                .expect("validated OpenType weight is positive"),
        )
    } else {
        font.custom_ot_values.os2_us_weight_class
    };
    let width = user("wdth").map_or(font.custom_ot_values.os2_us_width_class, |width| {
        const WIDTH_CLASSES: [(u16, f64); 9] = [
            (1, 50.0),
            (2, 62.5),
            (3, 75.0),
            (4, 87.5),
            (5, 100.0),
            (6, 112.5),
            (7, 125.0),
            (8, 150.0),
            (9, 200.0),
        ];
        WIDTH_CLASSES
            .into_iter()
            .min_by(|(_, left), (_, right)| (left - width).abs().total_cmp(&(right - width).abs()))
            .map(|(class, _)| class)
    });
    let style_bits = SelectionFlags::BOLD
        | SelectionFlags::ITALIC
        | SelectionFlags::REGULAR
        | SelectionFlags::OBLIQUE;
    let inherited = font.custom_ot_values.os2_fs_selection.unwrap_or(0) & !style_bits.bits();
    Ok(source::InstanceStyle {
        family_suffix: words.join(" "),
        linked_family: instance.style_map_family_name.clone(),
        linked_style: linked_style.to_owned(),
        typographic_style: style.to_owned(),
        weight,
        width,
        selection: inherited | flags.bits(),
    })
}

fn interpolate_static_kerning(
    font: &babelfont::Font,
    locations: &[Location],
    default: usize,
    location: &Location,
    instance: &mut babelfont::Master,
) -> Result<(), String> {
    instance.kerning.clear();
    let pairs: BTreeSet<_> = font
        .masters
        .iter()
        .flat_map(|master| master.kerning.keys())
        .collect();
    if pairs.is_empty() {
        return Ok(());
    }
    // The variable compiler includes the default and masters that supply any kerning.
    let mut sources = Vec::new();
    let mut kern_locations = Vec::new();
    for (index, (source, at)) in font.masters.iter().zip(locations).enumerate() {
        if index == default || !source.kerning.is_empty() {
            sources.push(source);
            kern_locations.push(at.clone());
        }
    }
    let weights = VariationModel::new(&kern_locations)?.weights(location)?;
    let [first, second] = [&font.first_kern_groups, &font.second_kern_groups].map(|groups| {
        let mut memberships = HashMap::new();
        for (group, members) in groups {
            let key = babelfont::SmolStr::from(format!("@{group}"));
            for member in members {
                memberships.insert(member.as_str(), key.clone());
            }
        }
        memberships
    });
    for pair in pairs {
        let (left, right) = pair;
        let left_group = first.get(left.as_str()).map(babelfont::SmolStr::as_str);
        let right_group = second.get(right.as_str()).map(babelfont::SmolStr::as_str);
        let mut adjustment = 0.0;
        for (source, weight) in sources.iter().zip(&weights) {
            let value = source.kerning.get(pair).copied().or_else(|| {
                group_fallback(left, right, left_group, right_group, |left, right| {
                    source.kerning.get(&(left.into(), right.into())).copied()
                })
            });
            adjustment += weight * f64::from(value.unwrap_or(0));
        }
        instance
            .kerning
            .insert(pair.clone(), metadata::kerning(adjustment)?);
    }
    Ok(())
}

fn propagate_static_component_anchors(font: &mut babelfont::Font) {
    fn resolve_anchors(
        font: &babelfont::Font,
        index_by_name: &HashMap<&str, usize>,
        glyph_index: usize,
        depth: usize,
    ) -> Vec<(String, kurbo::Point)> {
        let Some(glyph) = font.glyphs.0.get(glyph_index) else {
            return Vec::new();
        };
        let Some(layer) = glyph.layers.first() else {
            return Vec::new();
        };
        if !layer.anchors.is_empty() || depth > 8 {
            return layer
                .anchors
                .iter()
                .filter(|anchor| !anchor.name.is_empty())
                .map(|anchor| (anchor.name.clone(), kurbo::Point::new(anchor.x, anchor.y)))
                .collect();
        }
        let components: Vec<&babelfont::Component> = layer
            .shapes
            .iter()
            .filter_map(|shape| match shape {
                babelfont::Shape::Component(component) => Some(component),
                babelfont::Shape::Path(_) | babelfont::Shape::FormatSpecific(_) => None,
            })
            .collect();
        if components.is_empty() {
            return Vec::new();
        }
        let has_paths = layer
            .shapes
            .iter()
            .any(|shape| matches!(shape, babelfont::Shape::Path(_)));
        let mut mark_stack = glyph.codepoints.is_empty() && !has_paths && components.len() >= 2;
        let mut anchors: Vec<(String, kurbo::Point)> = Vec::new();
        for (index, component) in components.iter().enumerate() {
            let Some(&base_idx) = index_by_name.get(component.reference.as_str()) else {
                mark_stack = false;
                continue;
            };
            let inherited = resolve_anchors(font, index_by_name, base_idx, depth + 1);
            mark_stack &= inherited.iter().any(|(name, _)| name.starts_with('_'));
            let affine = component.transform.as_affine();
            for (name, point) in inherited {
                if name.starts_with('_') && !(mark_stack && index == 0) {
                    continue;
                }
                let point = affine * point;
                anchors.retain(|(candidate, _)| candidate != &name);
                anchors.push((name, point));
            }
        }
        if !mark_stack {
            anchors.retain(|(name, _)| !name.starts_with('_'));
        }
        anchors
    }

    let updates: Vec<(usize, Vec<babelfont::Anchor>)> = {
        let index_by_name: HashMap<&str, usize> = font
            .glyphs
            .0
            .iter()
            .enumerate()
            .map(|(idx, glyph)| (glyph.name.as_str(), idx))
            .collect();
        font.glyphs
            .0
            .iter()
            .enumerate()
            .filter_map(|(idx, glyph)| {
                let layer = glyph.layers.first()?;
                if !layer.anchors.is_empty()
                    || !layer
                        .shapes
                        .iter()
                        .any(|shape| matches!(shape, babelfont::Shape::Component(_)))
                {
                    return None;
                }
                let propagated = resolve_anchors(font, &index_by_name, idx, 0);
                (!propagated.is_empty()).then(|| {
                    let converted = propagated
                        .into_iter()
                        .map(|(name, point)| babelfont::Anchor {
                            x: point.x,
                            y: point.y,
                            name,
                            ..babelfont::Anchor::default()
                        })
                        .collect();
                    (idx, converted)
                })
            })
            .collect()
    };
    for (idx, anchors) in updates {
        if let Some(layer) = font.glyphs.0[idx].layers.first_mut() {
            layer.anchors = anchors;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::model::contour_strokes::ContourStroke;
    use kurbo::Shape as _;

    #[test]
    fn static_snapshot_interpolates_live_stroke_widths_between_light_and_bold() {
        let scratch =
            crate::helper_process::TemporaryDirectory::new("rb-static-stroke").expect("tempdir");
        let ds_path = scratch.path().join("Stroked.designspace");
        let light_ufo = scratch.path().join("Light.ufo");
        let bold_ufo = scratch.path().join("Bold.ufo");

        let make_ufo = |style: &str, stroke_width: f64| {
            let mut font = norad::Font::new();
            font.font_info.family_name = Some("Stroked".into());
            font.font_info.style_name = Some(style.into());
            font.font_info.units_per_em = Some(1000_u32.into());
            font.font_info.ascender = Some(800.0);
            font.font_info.descender = Some(-200.0);

            let mut notdef = norad::Glyph::new(".notdef");
            notdef.width = 500.0;
            font.default_layer_mut().insert_glyph(notdef);

            let mut glyph = norad::Glyph::new("I");
            glyph.width = 400.0;
            glyph.codepoints.insert('I');
            glyph.contours.push(norad::Contour::new(
                vec![
                    norad::ContourPoint::new(200.0, 0.0, norad::PointType::Move, false, None, None),
                    norad::ContourPoint::new(
                        200.0,
                        700.0,
                        norad::PointType::Line,
                        false,
                        None,
                        None,
                    ),
                ],
                None,
            ));
            ContourStroke::write_to_lib(
                &[ContourStroke {
                    contour_index: 0,
                    inherit: false,
                    width: Some(stroke_width),
                    height: None,
                    angle: None,
                    position: None,
                    start_cap: Some(crate::outline::effects::StrokeCap::Butt),
                    end_cap: Some(crate::outline::effects::StrokeCap::Butt),
                    join: Some(crate::outline::effects::StrokeJoin::Miter),
                    miter_limit: None,
                    remove_overlap: Some(true),
                }],
                &mut glyph.lib,
            );
            font.default_layer_mut().insert_glyph(glyph);
            font
        };

        make_ufo("Light", 40.0)
            .save(&light_ufo)
            .expect("save light");
        make_ufo("Bold", 160.0).save(&bold_ufo).expect("save bold");
        std::fs::write(
            &ds_path,
            r#"<designspace format="5.0">
  <axes>
    <axis tag="wght" name="Weight" minimum="300" default="300" maximum="700"/>
  </axes>
  <sources>
    <source filename="Light.ufo" name="Light" familyname="Stroked" stylename="Light">
      <location><dimension name="Weight" xvalue="300"/></location>
    </source>
    <source filename="Bold.ufo" name="Bold" familyname="Stroked" stylename="Bold">
      <location><dimension name="Weight" xvalue="700"/></location>
    </source>
  </sources>
</designspace>"#,
        )
        .expect("write designspace");

        let project = Project::load(&ds_path).expect("load stroked designspace");
        let light_loc = Location::from([("Weight".to_owned(), 0.0)]);
        let mid_loc = Location::from([("Weight".to_owned(), 0.5)]);
        let bold_loc = Location::from([("Weight".to_owned(), 1.0)]);

        let light_compiled = project.compile_static(&light_loc).expect("compile Light");
        let mid_compiled = project.compile_static(&mid_loc).expect("compile Mid");
        let bold_compiled = project.compile_static(&bold_loc).expect("compile Bold");

        let light_w = light_compiled
            .outline("I", &[])
            .unwrap()
            .unwrap()
            .bounding_box()
            .width();
        let mid_w = mid_compiled
            .outline("I", &[])
            .unwrap()
            .unwrap()
            .bounding_box()
            .width();
        let bold_w = bold_compiled
            .outline("I", &[])
            .unwrap()
            .unwrap()
            .bounding_box()
            .width();

        assert!(
            (light_w - 40.0).abs() < 3.0,
            "expected Light stroke width ~40, got {light_w}"
        );
        assert!(
            (mid_w - 100.0).abs() < 3.0,
            "expected midpoint stroke width ~100, got {mid_w}"
        );
        assert!(
            (bold_w - 160.0).abs() < 3.0,
            "expected Bold stroke width ~160, got {bold_w}"
        );
    }
}
