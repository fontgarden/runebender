// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Project smart axes and their per-component placements into OpenType VARC.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use babelfont::{Component, Font, LayerType, Shape, Tag};
use fontdrasil::{
    coords::{DesignCoord, NormalizedCoord, NormalizedLocation, UserCoord},
    variations::VariationModel,
};
use write_fonts::{
    FontBuilder,
    read::{FontRef, TableProvider as _},
    tables::{
        layout::CoverageFormat1,
        varc::{
            CoverageTable, DecomposedTransform, VarComponent, VarCompositeGlyph, Varc,
            VarcVariationIndex,
        },
        variations::mivs_builder::{MultiItemVariationStoreBuilder, SparseRegion},
    },
};

use super::super::project::Project;
use super::super::variable::LayerId;

const FONTRA_TRANSFORM: &str = "com.runebender.compiler.fontraTransform";

/// Bake variable placements into ordinary outlines without exposing the local axes.
pub(super) fn flatten_components(font: &mut Font) -> Result<(), String> {
    use babelfont::filters::{DecomposeComponentReferences, FontFilter as _};

    let bases: BTreeSet<_> = font
        .glyphs
        .iter()
        .flat_map(|glyph| &glyph.layers)
        .flat_map(|layer| &layer.shapes)
        .filter_map(|shape| match shape {
            Shape::Component(component) if !component.location.is_empty() => {
                Some(component.reference.clone())
            }
            _ => None,
        })
        .collect();
    DecomposeComponentReferences::new(Some(bases))
        .apply(font)
        .map_err(|error| error.to_string())?;
    for glyph in &mut font.glyphs.0 {
        glyph
            .layers
            .retain(|layer| layer.smart_component_location.is_empty());
        glyph.component_axes.clear();
    }
    Ok(())
}

/// Populate the transport fields that the pinned Babelfont smart-axis filter consumes.
pub(super) fn project_axes(
    project: &Project,
    font: &mut Font,
    default: &LayerId,
) -> Result<(), String> {
    let local_axes: HashMap<_, _> = font
        .glyphs
        .iter()
        .filter_map(|glyph| {
            let axes = project.document_smart_component_axes(&glyph.name, default)?;
            Some((glyph.name.clone(), axes))
        })
        .collect();
    // Prefix internal names to avoid collisions with global Width and Weight axes.
    let internal_name = |name: &str| format!("Component {name}");
    for glyph in &mut font.glyphs.0 {
        if let Some(axes) = local_axes.get(&glyph.name) {
            glyph.component_axes = axes
                .axes()
                .iter()
                .map(|axis| {
                    let mut backend =
                        babelfont::Axis::new(internal_name(axis.name()), Tag::new(b"V000"));
                    backend.min = Some(UserCoord::new(axis.bottom_value().min(axis.top_value())));
                    backend.default = Some(UserCoord::new(axis.default_value()));
                    backend.max = Some(UserCoord::new(axis.bottom_value().max(axis.top_value())));
                    backend.hidden = true;
                    backend
                })
                .collect();
        }
        let Some(view) = project.document_glyph(&glyph.name) else {
            continue;
        };
        for id in view.layer_ids() {
            let Some(layer) = glyph.get_layer_mut(&super::super::babelfont::layer_key(id)) else {
                continue;
            };
            let Some(drawing) = view.layer(id) else {
                continue;
            };
            if let (Some(axes), Some(pole)) =
                (local_axes.get(view.name()), drawing.smart_component_pole())
                && axes
                    .axes()
                    .iter()
                    .any(|axis| pole.coordinate(axis) != axis.default_value())
            {
                let master = font
                    .masters
                    .iter()
                    .find(|master| master.id == id.source.0.to_string())
                    .ok_or("smart pole has no owning master")?;
                layer.location = Some(master.location.clone());
                layer.is_background = false;
                for axis in axes.axes() {
                    layer.smart_component_location.insert(
                        internal_name(axis.name()),
                        DesignCoord::new(pole.coordinate(axis)),
                    );
                }
            }
            let components = layer.shapes.iter_mut().filter_map(|shape| match shape {
                Shape::Component(component) => Some(component),
                Shape::Path(_) | Shape::FormatSpecific(_) => None,
            });
            for (component, authored) in components.zip(drawing.components()) {
                if let Some(transform) = authored.fontra_transform() {
                    component
                        .format_specific
                        .insert(FONTRA_TRANSFORM.into(), transform);
                }
                if let Some(axes) = local_axes.get(&component.reference) {
                    for axis in axes.axes() {
                        if axis.top_value() == axis.bottom_value() {
                            continue;
                        }
                        let value = drawing
                            .smart_component_value(authored.id(), axis.name())
                            .unwrap_or(axis.default_value());
                        component.location.insert(
                            internal_name(axis.name()),
                            DesignCoord::new(value.clamp(
                                axis.bottom_value().min(axis.top_value()),
                                axis.bottom_value().max(axis.top_value()),
                            )),
                        );
                    }
                }
                for axis in &font.axes {
                    let name = axis.name();
                    if local_axes
                        .get(&component.reference)
                        .is_some_and(|local| local.axes().iter().any(|axis| axis.name() == name))
                    {
                        continue;
                    }
                    if let Some(value) = drawing.smart_component_value(authored.id(), &name) {
                        component.location.insert(name, DesignCoord::new(value));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Babelfont uses the reserved V000 through V999 tags for normalized local axes.
pub(super) fn validate_internal_axes(font: &Font) -> Result<(), String> {
    let names: BTreeSet<_> = font
        .glyphs
        .iter()
        .flat_map(|glyph| glyph.component_axes.iter().map(babelfont::Axis::name))
        .collect();
    if names.len() > 1000 {
        return Err("VARC supports up to 1000 distinct local axes".into());
    }
    for (index, name) in names.iter().enumerate() {
        let reserved = format!("V{index:03}");
        if font
            .axes
            .iter()
            .any(|axis| axis.name() == *name || axis.tag.to_string() == reserved)
        {
            return Err(format!(
                "local VARC axis {name} or allocated tag {reserved} conflicts with a font axis"
            ));
        }
    }
    Ok(())
}

type LayerComponents = (NormalizedLocation, Vec<Component>);

struct Composite {
    name: String,
    layers: Vec<LayerComponents>,
    own_paths: bool,
}

pub(super) struct Plan {
    axes: Vec<babelfont::Axis>,
    composites: Vec<Composite>,
    global_dependents: HashSet<String>,
}

impl Plan {
    /// Take the per-glyph variable placements before fontc consumes the source.
    pub(super) fn take(font: &mut Font) -> Result<Self, String> {
        let mut composites = Vec::new();
        let global_dependents = global_axis_dependents(font)?;
        let masters: HashMap<_, _> = font
            .masters
            .iter()
            .map(|master| (&master.id, &master.location))
            .collect();
        for glyph in &mut font.glyphs.0 {
            if !glyph.layers.iter().any(|layer| layer.is_smart_composite()) {
                continue;
            }
            let mut layers: Vec<LayerComponents> = Vec::new();
            let mut own_paths = false;
            for layer in &mut glyph.layers {
                let location = layer.location.as_ref().or_else(|| match &layer.master {
                    LayerType::DefaultForMaster(id) => masters.get(id).copied(),
                    _ => None,
                });
                let Some(location) = location.filter(|_| !layer.is_background) else {
                    continue;
                };
                let normalized = font
                    .axes
                    .iter()
                    .map(|axis| {
                        let at = location
                            .get(axis.tag)
                            .map(|value| axis.normalize_designspace_value(value))
                            .transpose()
                            .map_err(|error| error.to_string())?
                            .unwrap_or_default();
                        Ok((axis.tag, at))
                    })
                    .collect::<Result<NormalizedLocation, String>>()?;
                own_paths |= layer.has_paths();
                layers.push((normalized, layer.components().cloned().collect()));
                layer.clear_components();
            }
            let base = layers
                .iter()
                .position(|(at, _)| !at.has_any_non_zero())
                .ok_or_else(|| {
                    format!("{}: variable composite has no default layer", glyph.name)
                })?;
            layers.swap(0, base);
            if layers.iter().skip(1).any(|(_, components)| {
                !components
                    .iter()
                    .map(|c| &c.reference)
                    .eq(layers[0].1.iter().map(|c| &c.reference))
            }) {
                return Err(format!(
                    "{}: variable component references differ across sources",
                    glyph.name
                ));
            }
            composites.push(Composite {
                name: glyph.name.to_string(),
                layers,
                own_paths,
            });
        }
        Ok(Self {
            axes: font.axes.clone(),
            composites,
            global_dependents,
        })
    }

    /// Write against the compiled fvar axis order, which can differ from the source order.
    pub(super) fn finish(
        self,
        bytes: Vec<u8>,
        glyph_order: &fontir::ir::GlyphOrder,
    ) -> Result<Vec<u8>, String> {
        let font = FontRef::new(&bytes).map_err(|error| error.to_string())?;
        let fvar = font.fvar().map_err(|error| error.to_string())?;
        let order: Vec<Tag> = fvar
            .axes()
            .map_err(|error| error.to_string())?
            .iter()
            .map(|axis| axis.axis_tag())
            .collect();
        let indices: BTreeMap<_, _> = order.iter().copied().zip(0_u16..).collect();
        let mut glyphs = BTreeMap::new();
        let mut store = MultiItemVariationStoreBuilder::new();
        for composite in self.composites {
            let composite_id = glyph_order
                .glyph_id(composite.name.as_str())
                .ok_or_else(|| {
                    format!(
                        "VARC composite {} is missing from compiled glyph order",
                        composite.name
                    )
                })?;
            let model = VariationModel::new(
                composite.layers.iter().map(|(at, _)| at.clone()).collect(),
                order.clone(),
            );
            let mut result = Vec::new();
            for (i, base) in composite.layers[0].1.iter().enumerate() {
                let id = glyph_order
                    .glyph_id(base.reference.as_str())
                    .ok_or_else(|| {
                        format!(
                            "VARC component {} is missing from compiled glyph order",
                            base.reference
                        )
                    })?;
                let reset = !self.global_dependents.contains(base.reference.as_str());
                let mut locations = BTreeSet::new();
                for (_, parts) in &composite.layers {
                    locations.extend(parts[i].location.keys());
                }
                let mut axis_data = BTreeMap::new();
                for name in locations {
                    let axis = self
                        .axes
                        .iter()
                        .find(|axis| axis.name() == *name)
                        .ok_or_else(|| format!("unknown variable component axis {name}"))?;
                    let Some(&idx) = indices.get(&axis.tag) else {
                        continue;
                    };
                    axis_data.insert(idx, (name, axis));
                }
                let mut axis_masters = HashMap::new();
                let mut transform_masters = HashMap::new();
                for (at, parts) in &composite.layers {
                    let c = &parts[i];
                    let values = axis_data
                        .values()
                        .map(|(name, axis)| {
                            let value = match c.location.get(*name) {
                                Some(value) => axis
                                    .normalize_designspace_value(*value)
                                    .map_err(|e| e.to_string())?,
                                None if reset => NormalizedCoord::default(),
                                None => at.get(axis.tag).unwrap_or_default(),
                            };
                            Ok(f64::from(value.to_f2dot14().to_bits()))
                        })
                        .collect::<Result<Vec<_>, String>>()?;
                    axis_masters.insert(at.clone(), values);
                    transform_masters.insert(at.clone(), transform_values(c)?.to_vec());
                }
                let base_at = &composite.layers[0].0;
                let axis_values: BTreeMap<_, _> = axis_data
                    .keys()
                    .copied()
                    .zip(
                        axis_masters[base_at]
                            .iter()
                            .map(|&value| f32::from(quantized_i16(value)) / 16384.0),
                    )
                    .collect();
                let fields = &transform_masters[base_at];
                // Encode every transform field so the delta vector has a fixed layout even if
                // a field first becomes non-identity away from the default master.
                let transform = DecomposedTransform {
                    translate_x: Some(fields[0]),
                    translate_y: Some(fields[1]),
                    rotation: Some(fields[2] / 4096.0),
                    scale_x: Some(fields[3] / 1024.0),
                    scale_y: Some(fields[4] / 1024.0),
                    skew_x: Some(fields[5] / 4096.0),
                    skew_y: Some(fields[6] / 4096.0),
                    center_x: Some(fields[7]),
                    center_y: Some(fields[8]),
                };
                result.push(VarComponent {
                    gid: id.into(),
                    reset_unspecified_axes: reset,
                    condition_index: None,
                    axis_values: (!axis_values.is_empty()).then_some(axis_values),
                    axis_values_var_index: store_deltas(
                        &model,
                        &indices,
                        &axis_masters,
                        &mut store,
                    )?,
                    transform,
                    transform_var_index: store_deltas(
                        &model,
                        &indices,
                        &transform_masters,
                        &mut store,
                    )?,
                });
            }
            if composite.own_paths {
                result.push(VarComponent {
                    gid: composite_id.into(),
                    reset_unspecified_axes: false,
                    condition_index: None,
                    axis_values: None,
                    axis_values_var_index: None,
                    transform: DecomposedTransform::default(),
                    transform_var_index: None,
                });
            }
            glyphs.insert(composite_id, VarCompositeGlyph(result));
        }
        let (coverage, glyphs) = glyphs.into_iter().unzip();
        let varc = Varc::new_from_composite_glyphs(
            CoverageTable::Format1(CoverageFormat1::new(coverage)),
            store,
            vec![],
            glyphs,
        );
        let mut builder = FontBuilder::new();
        builder.add_table(&varc).map_err(|e| e.to_string())?;
        builder.copy_missing_tables(font);
        Ok(builder.build())
    }
}

/// A component inherits global coordinates when any drawing in its reference tree varies on them.
fn global_axis_dependents(font: &Font) -> Result<HashSet<String>, String> {
    let local_tags: HashSet<_> = font
        .glyphs
        .iter()
        .flat_map(|glyph| glyph.component_axes.iter().map(|axis| axis.tag))
        .collect();
    let global_defaults = font
        .axes
        .iter()
        .filter(|axis| !local_tags.contains(&axis.tag))
        .map(|axis| {
            let default = axis
                .userspace_to_designspace(axis.default.unwrap_or_default())
                .map_err(|error| error.to_string())?;
            Ok((axis.tag, default))
        })
        .collect::<Result<Vec<_>, String>>()?;
    if global_defaults.is_empty() {
        return Ok(HashSet::new());
    }
    let masters: HashMap<_, _> = font
        .masters
        .iter()
        .map(|master| (&master.id, &master.location))
        .collect();
    let mut pending = Vec::new();
    let mut parents: HashMap<_, Vec<_>> = HashMap::new();
    for glyph in font.glyphs.iter() {
        for layer in glyph.layers.iter().filter(|layer| !layer.is_background) {
            let location = layer.location.as_ref().or_else(|| match &layer.master {
                LayerType::DefaultForMaster(id) => masters.get(id).copied(),
                _ => None,
            });
            let Some(location) = location else {
                continue;
            };
            if global_defaults
                .iter()
                .any(|&(tag, default)| location.get(tag).is_some_and(|at| at != default))
            {
                pending.push(glyph.name.as_str());
            }
            for child in layer.components() {
                parents
                    .entry(child.reference.as_str())
                    .or_default()
                    .push(glyph.name.as_str());
            }
        }
    }
    let mut varying = HashSet::new();
    while let Some(name) = pending.pop() {
        if varying.insert(name.to_owned())
            && let Some(dependents) = parents.get(name)
        {
            pending.extend(dependents.iter().copied());
        }
    }
    Ok(varying)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "coordinates come from an F2Dot14 bit pattern"
)]
fn quantized_i16(value: f64) -> i16 {
    value as i16
}

fn transform_values(component: &Component) -> Result<[f64; 9], String> {
    use super::super::model::smart_components::FontraTransform;

    let transform = if let Some(native) = component.format_specific.get(FONTRA_TRANSFORM) {
        FontraTransform::read(native)
    } else {
        // Resolve the affine first because Glyphs and Fontra use different transform orders.
        let [a, b, c, d, x, y] = component.transform.as_affine().as_coeffs();
        let sx = a.hypot(b);
        let (angle, sy, skew) = if sx == 0.0 {
            ((-c).atan2(d), c.hypot(d), 0.0)
        } else {
            (
                b.atan2(a),
                (a * d - b * c) / sx,
                ((a * c + b * d) / (sx * sx)).atan(),
            )
        };
        FontraTransform {
            translation: (x, y),
            rotation: angle,
            scale: (sx, sy),
            skew: (skew, 0.0),
            center: (0.0, 0.0),
        }
    };
    let pi = std::f64::consts::PI;
    let encoded = [
        transform.translation.0,
        transform.translation.1,
        transform.rotation * 4096.0 / pi,
        transform.scale.0 * 1024.0,
        transform.scale.1 * 1024.0,
        -transform.skew.0 * 4096.0 / pi,
        transform.skew.1 * 4096.0 / pi,
        transform.center.0,
        transform.center.1,
    ]
    .map(f64::round);
    if encoded
        .iter()
        .any(|v| !(f64::from(i16::MIN)..=f64::from(i16::MAX)).contains(v))
    {
        return Err("variable component transform is outside the VARC field range".into());
    }
    Ok(encoded)
}

fn store_deltas(
    model: &VariationModel,
    indices: &BTreeMap<Tag, u16>,
    values: &HashMap<NormalizedLocation, Vec<f64>>,
    store: &mut MultiItemVariationStoreBuilder,
) -> Result<Option<VarcVariationIndex>, String> {
    if values.values().all(|v| Some(v) == values.values().next()) {
        return Ok(None);
    }
    let mut deltas = Vec::new();
    for (region, values) in model.deltas(values).map_err(|e| e.to_string())? {
        let axes = region
            .iter()
            .filter_map(|(tag, tent)| {
                Some((
                    *indices.get(tag)?,
                    tent.min.to_f2dot14(),
                    tent.peak.to_f2dot14(),
                    tent.max.to_f2dot14(),
                ))
            })
            .collect();
        let region = SparseRegion::new(axes);
        if region.is_empty() {
            continue;
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "deltas are differences of quantized i16 coordinates"
        )]
        let values = values.iter().map(|&v| v as i32).collect::<Vec<_>>();
        deltas.push((region, values));
    }
    let index = store.add_deltas(deltas).map_err(|e| e.to_string())?;
    Ok(Some(VarcVariationIndex::PendingVariationIndex(index)))
}
