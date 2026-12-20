// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Cross-axis (`avar` v2) coordinate resolution and OpenType table patching.

use std::collections::{HashMap, HashSet};

use fontdrasil::{
    coords::{NormalizedCoord, NormalizedLocation, UserLocation},
    orchestration::Access,
    types::Axes,
    variations::VariationModel,
};
use write_fonts::{
    FontBuilder, dump_table,
    read::{FontData, FontRead, FontRef},
    tables::{
        avar::{Avar, AxisValueMap, SegmentMaps},
        fvar::{Fvar, VariationAxisRecord},
        variations::{DeltaSetIndexMap, ivs_builder::VariationStoreBuilder},
    },
    types::{F2Dot14, Fixed, Tag},
};

use crate::font::model::designspace::{CanonicalCompilerStructure, CanonicalDesignspace};

/// Compiler-snapshot key carrying sparse normalized cross-axis (`avar` v2) mappings.
const CROSS_AXIS_MAPPINGS_KEY: &str = "com.runebender.compiler.crossAxisMappings";

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
struct SnapshotCrossAxisMapping {
    input: Vec<(String, f64)>,
    output: Vec<(String, f64)>,
}

#[derive(Debug)]
pub(in crate::font) struct CrossAxisResolver {
    fvar: Vec<u8>,
    avar: Vec<u8>,
    design_fvar: Vec<u8>,
    design_avar: Vec<u8>,
}

impl CrossAxisResolver {
    /// Build a resolver from a canonical Designspace's cross-axis mappings, if any.
    pub(in crate::font) fn from_designspace(
        designspace: &CanonicalDesignspace,
    ) -> Result<Option<Self>, String> {
        let mappings = designspace.cross_axis_mappings();
        if mappings.is_empty() {
            return Ok(None);
        }
        let axes = designspace
            .axes()
            .iter()
            .map(|axis| axis.coordinates.fontdrasil_axis())
            .collect::<Result<Vec<_>, String>>()?;
        let pairs = mappings
            .iter()
            .map(|mapping| mapping.to_normalized_pair(designspace.axes()))
            .collect::<Result<Vec<_>, String>>()?;
        Self::new(&Axes::new(axes), pairs).map(Some)
    }

    /// Attach sparse normalized cross-axis mappings to a variable compiler snapshot.
    pub(super) fn attach_to_snapshot(
        structure: &CanonicalCompilerStructure,
        font: &mut babelfont::Font,
    ) -> Result<(), String> {
        if structure.cross_axis_mappings.is_empty() {
            return Ok(());
        }
        let encode = |location: NormalizedLocation| {
            location
                .iter()
                .map(|(tag, value)| (tag.to_string(), value.to_f64()))
                .collect::<Vec<_>>()
        };
        let encoded = structure
            .cross_axis_mappings
            .iter()
            .map(|mapping| {
                let (input, output) = mapping.to_normalized_pair(&structure.axes)?;
                Ok(SnapshotCrossAxisMapping {
                    input: encode(input),
                    output: encode(output),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        font.format_specific.insert(
            CROSS_AXIS_MAPPINGS_KEY.into(),
            serde_json::to_value(encoded).map_err(|error| error.to_string())?,
        );
        Ok(())
    }

    /// Remove and resolve cross-axis mappings carried by a variable compiler snapshot.
    pub(super) fn take_from_snapshot(font: &mut babelfont::Font) -> Result<Option<Self>, String> {
        let Some(raw) = font.format_specific.remove(CROSS_AXIS_MAPPINGS_KEY) else {
            return Ok(None);
        };
        if font.axes.is_empty() {
            return Ok(None);
        }
        let encoded: Vec<SnapshotCrossAxisMapping> =
            serde_json::from_value(raw).map_err(|error| error.to_string())?;
        if encoded.is_empty() {
            return Ok(None);
        }
        let axes = font
            .axes
            .iter()
            .map(|axis| {
                axis.try_into()
                    .map_err(|error: babelfont::BabelfontError| error.to_string())
            })
            .collect::<Result<Vec<fontdrasil::types::Axis>, String>>()?;
        let decode = |entries: Vec<(String, f64)>| {
            let mut out = NormalizedLocation::new();
            for (tag, value) in entries {
                if !value.is_finite() {
                    return Err("cross-axis mapping contains a non-finite coordinate".into());
                }
                let tag = tag
                    .parse()
                    .map_err(|_| format!("invalid cross-axis mapping tag {tag}"))?;
                out.insert(tag, NormalizedCoord::new(value));
            }
            Ok::<_, String>(out)
        };
        let pairs = encoded
            .into_iter()
            .map(|mapping| Ok((decode(mapping.input)?, decode(mapping.output)?)))
            .collect::<Result<Vec<_>, String>>()?;
        Self::new(&Axes::new(axes), pairs).map(Some)
    }

    pub(super) fn new(
        axes: &Axes,
        mappings: impl IntoIterator<Item = (NormalizedLocation, NormalizedLocation)>,
    ) -> Result<Self, String> {
        let tags = axes.axis_order();
        let axis_count = u16::try_from(tags.len()).map_err(|error| error.to_string())?;
        if axes.is_empty() || axes.iter().any(|axis| axis.is_point()) {
            return Err("cross-axis mappings require continuous, non-point axes".into());
        }
        let mut rows = HashMap::new();
        let mut encoded_inputs = HashSet::new();
        for (mut input, output) in mappings {
            if input
                .iter()
                .chain(output.iter())
                .any(|(tag, value)| !tags.contains(tag) || !(-1.0..=1.0).contains(&value.to_f64()))
            {
                return Err("unknown axis or out-of-range coordinate in cross-axis mapping".into());
            }
            for tag in &tags {
                if input.get(*tag).is_none() {
                    input.insert(*tag, NormalizedCoord::default());
                }
            }
            let deltas = tags
                .iter()
                .map(|tag| {
                    let at = input.get(*tag).unwrap_or_default().to_f64();
                    output
                        .get(*tag)
                        .map_or(0.0, |to| (to.to_f64() - at) * 16384.0)
                })
                .collect::<Vec<_>>();
            if input.is_default() && deltas.iter().any(|&delta| delta != 0.0) {
                return Err("cross-axis mapping moves the default design location".into());
            }
            let encoded = tags
                .iter()
                .map(|tag| F2Dot14::from(input.get(*tag).unwrap_or_default()).to_bits())
                .collect::<Vec<_>>();
            if encoded.iter().all(|value| *value == 0) && !input.is_default() {
                return Err("cross-axis mapping input rounds to the default location".into());
            }
            if !encoded_inputs.insert(encoded) {
                return Err("cross-axis mapping inputs coincide at OpenType precision".into());
            }
            rows.insert(input, deltas);
        }
        let origin = tags
            .iter()
            .map(|&tag| (tag, NormalizedCoord::default()))
            .collect();
        rows.entry(origin).or_insert_with(|| vec![0.0; tags.len()]);

        let model = VariationModel::new(rows.keys().cloned().collect(), tags.clone());
        let regions = model.deltas(&rows).map_err(|error| error.to_string())?;
        let mut builder = VariationStoreBuilder::new(axis_count);
        let indices = (0..tags.len())
            .map(|axis| {
                let deltas = regions
                    .iter()
                    .map(|(region, deltas)| {
                        let value = deltas[axis];
                        if !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&value) {
                            return Err(
                                "cross-axis variation delta exceeds the OpenType store range",
                            );
                        }
                        #[expect(
                            clippy::cast_possible_truncation,
                            reason = "the model already rounded the checked delta"
                        )]
                        let value = value as i32;
                        Ok((region.to_write_fonts_variation_region(axes), value))
                    })
                    .collect::<Result<_, _>>()?;
                Ok(builder.add_deltas(deltas))
            })
            .collect::<Result<Vec<_>, &str>>()?;
        let (store, index_map) = builder.build();
        let index_map: DeltaSetIndexMap = indices
            .iter()
            .map(|index| {
                index_map
                    .get(*index)
                    .map(Into::into)
                    .unwrap_or(write_fonts::tables::variations::common_builder::NO_VARIATION_INDEX)
            })
            .collect();
        let identity_segment = SegmentMaps::new(
            [-1.0, 0.0, 1.0]
                .map(|value| {
                    let value = F2Dot14::from_f32(value);
                    AxisValueMap::new(value, value)
                })
                .to_vec(),
        );
        let identity = vec![identity_segment; tags.len()];
        let mut avar = avar1(axes)?.unwrap_or_else(|| Avar::new(identity.clone()));
        avar.var_store = store.into();
        avar.axis_index_map = index_map.into();

        // Only the fvar axis records participate in normalization.
        let mut fvar = Fvar::default();
        fvar.axis_instance_arrays.axes = axes
            .iter()
            .map(|axis| VariationAxisRecord {
                axis_tag: axis.tag,
                min_value: axis.min.into(),
                default_value: axis.default.into(),
                max_value: axis.max.into(),
                ..Default::default()
            })
            .collect();

        let mut design_fvar = fvar.clone();
        for axis in &mut design_fvar.axis_instance_arrays.axes {
            axis.min_value = Fixed::NEG_ONE;
            axis.default_value = Fixed::ZERO;
            axis.max_value = Fixed::ONE;
        }
        let mut design_avar = avar.clone();
        design_avar.axis_segment_maps = identity;
        Ok(Self {
            fvar: dump_table(&fvar).map_err(|error| error.to_string())?,
            avar: dump_table(&avar).map_err(|error| error.to_string())?,
            design_fvar: dump_table(&design_fvar).map_err(|error| error.to_string())?,
            design_avar: dump_table(&design_avar).map_err(|error| error.to_string())?,
        })
    }

    pub(super) fn remap(&self, location: &UserLocation) -> Result<NormalizedLocation, String> {
        Self::evaluate(&self.fvar, &self.avar, location)
    }

    pub(in crate::font) fn remap_normalized(
        &self,
        location: &NormalizedLocation,
    ) -> Result<NormalizedLocation, String> {
        let as_user = location
            .iter()
            .map(|(&tag, value)| (tag, fontdrasil::coords::UserCoord::new(value.to_f64())))
            .collect();
        Self::evaluate(&self.design_fvar, &self.design_avar, &as_user)
    }

    /// Replace or insert this resolver's OpenType `avar` v2 table into a compiled variable font.
    pub(super) fn patch_avar2(&self, font_bytes: Vec<u8>) -> Result<Vec<u8>, String> {
        use skrifa::raw::TableProvider as _;

        let out = {
            let font = FontRef::new(&font_bytes).map_err(|error| error.to_string())?;
            let mut builder = FontBuilder::new();
            builder.add_raw(Tag::new(b"avar"), self.avar.clone());
            builder.copy_missing_tables(font);
            builder.build()
        };
        let verified = FontRef::new(&out).map_err(|error| error.to_string())?;
        let fvar = verified.fvar().map_err(|error| error.to_string())?;
        let avar = verified.avar().map_err(|error| error.to_string())?;
        if avar.version().major != 2 || avar.var_store().is_none() {
            return Err("patched avar table does not contain version 2 variation data".into());
        }
        if fvar.axis_count() != avar.axis_count() {
            return Err(format!(
                "patched avar axis count ({}) does not match fvar axis count ({})",
                avar.axis_count(),
                fvar.axis_count()
            ));
        }
        Ok(out)
    }

    fn evaluate(
        fvar: &[u8],
        avar: &[u8],
        location: &UserLocation,
    ) -> Result<NormalizedLocation, String> {
        let fvar = write_fonts::read::tables::fvar::Fvar::read(FontData::new(fvar))
            .map_err(|error| error.to_string())?;
        let avar = write_fonts::read::tables::avar::Avar::read(FontData::new(avar))
            .map_err(|error| error.to_string())?;
        let axes = fvar.axes().map_err(|error| error.to_string())?;
        let coordinates = location
            .iter()
            .map(|(tag, value)| (*tag, Fixed::from_f64(value.to_f64())));
        let mut output = vec![F2Dot14::ZERO; axes.len()];
        fvar.user_to_normalized(Some(&avar), coordinates, &mut output);
        Ok(axes
            .iter()
            .zip(output)
            .map(|(axis, value)| (axis.axis_tag(), NormalizedCoord::new(value.to_f64())))
            .collect())
    }
}

fn avar1(axes: &Axes) -> Result<Option<Avar>, String> {
    use fontir::orchestration::{Context as IrContext, Flags, WorkId};

    let ir = IrContext::new_root(Flags::empty());
    let write = ir.copy_for_work(Access::None, Access::Variant(WorkId::StaticMetadata));
    let metadata = fontir::ir::StaticMetadata::new(
        1000,
        HashMap::new(),
        axes.clone().into_inner(),
        Vec::new(),
        [NormalizedLocation::new()].into(),
        None,
        0.0,
        None,
        false,
    )
    .map_err(|error| error.to_string())?;
    write.static_metadata.set(metadata);
    let backend = fontbe::orchestration::Context::new_root(Flags::empty(), None, None, false, &ir);
    let work = fontbe::avar::create_avar_work();
    work.exec(&backend.copy_for_work(work.read_access(), work.write_access()))
        .map_err(|error| error.to_string())?;
    Ok(backend.copy_read_only().avar.get().as_ref().clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fontdrasil::coords::{CoordConverter, DesignCoord, NormalizedCoord, UserCoord};

    const WIDTH: Tag = Tag::new(b"wdth");
    const WEIGHT: Tag = Tag::new(b"wght");

    fn location(values: &[(Tag, f64)]) -> NormalizedLocation {
        values
            .iter()
            .map(|&(tag, value)| (tag, NormalizedCoord::new(value)))
            .collect()
    }

    fn user_location(values: &[(Tag, f64)]) -> UserLocation {
        values
            .iter()
            .map(|&(tag, value)| (tag, UserCoord::new(value)))
            .collect()
    }

    fn axes(cross_mapping: bool) -> Axes {
        let range = if cross_mapping {
            vec![(-1.0, -1.0), (0.0, 0.0), (0.5, 0.75), (1.0, 1.0)]
        } else {
            vec![(-1.0, -1.0), (0.0, 0.0), (1.0, 1.0)]
        };
        let converter = CoordConverter::new(
            range
                .into_iter()
                .map(|(u, d)| (UserCoord::new(u), DesignCoord::new(d)))
                .collect(),
            1,
        )
        .unwrap();
        Axes::new(
            Axes::for_test(&["wght", "wdth"])
                .into_inner()
                .into_iter()
                .map(|mut axis| {
                    axis.min = UserCoord::new(-1.0);
                    axis.default = UserCoord::new(0.0);
                    axis.max = UserCoord::new(1.0);
                    axis.converter = if axis.tag == WEIGHT {
                        converter.clone()
                    } else {
                        axis.default_converter()
                    };
                    axis
                })
                .collect(),
        )
    }

    #[test]
    fn remaps_one_axis_based_on_both_axes_and_leaves_unspecified_output_unchanged() {
        let axes = axes(false);
        let origin = location(&[(WEIGHT, 0.0), (WIDTH, 0.0)]);
        let corner = location(&[(WEIGHT, 1.0), (WIDTH, 1.0)]);
        let resolver =
            CrossAxisResolver::new(&axes, [(corner.clone(), location(&[(WEIGHT, 0.5)]))]).unwrap();
        for (input, expected) in [
            (origin.clone(), origin.clone()),
            (corner, location(&[(WEIGHT, 0.5), (WIDTH, 1.0)])),
            (
                location(&[(WEIGHT, 0.5), (WIDTH, 0.5)]),
                location(&[(WEIGHT, 0.375), (WIDTH, 0.5)]),
            ),
            (
                location(&[(WEIGHT, 1.0), (WIDTH, 0.0)]),
                location(&[(WEIGHT, 1.0), (WIDTH, 0.0)]),
            ),
        ] {
            let user = input
                .iter()
                .map(|(tag, value)| (*tag, UserCoord::new(value.to_f64())))
                .collect();
            assert_eq!(resolver.remap(&user).unwrap(), expected);
            assert_eq!(resolver.remap_normalized(&input).unwrap(), expected);
        }
    }

    #[test]
    fn uses_the_pinned_avar1_writer_before_the_cross_axis_delta() {
        let resolver = CrossAxisResolver::new(
            &axes(true),
            [(
                location(&[(WEIGHT, 1.0), (WIDTH, 1.0)]),
                location(&[(WEIGHT, 0.5)]),
            )],
        )
        .unwrap();
        let user = user_location(&[(WEIGHT, 0.5), (WIDTH, 0.5)]);
        assert_eq!(
            resolver.remap(&user).unwrap(),
            location(&[(WEIGHT, 0.5625), (WIDTH, 0.5)])
        );
    }

    #[test]
    fn rejects_duplicate_inputs_and_shifting_the_default() {
        let axes = axes(false);
        let corner = location(&[(WEIGHT, 1.0)]);
        let origin = location(&[]);
        assert!(
            CrossAxisResolver::new(
                &axes,
                [(corner.clone(), origin.clone()), (corner, origin.clone())]
            )
            .is_err()
        );
        assert!(CrossAxisResolver::new(&axes, [(origin, location(&[(WEIGHT, 0.5)]))]).is_err());
    }

    #[test]
    fn patch_avar2_embeds_readable_v2_table_into_compiled_variable_ttf() {
        use skrifa::raw::TableProvider as _;

        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/core/Core.designspace");
        let project = crate::font::project::Project::load(&path).unwrap();
        let compiled = project.compile().unwrap();
        let axes = Axes::new(
            project
                .document_designspace()
                .unwrap()
                .axes()
                .iter()
                .map(|axis| axis.coordinates.fontdrasil_axis().unwrap())
                .collect(),
        );
        let resolver = CrossAxisResolver::new(
            &axes,
            [(location(&[(WEIGHT, 1.0)]), location(&[(WEIGHT, 0.75)]))],
        )
        .unwrap();
        let patched = resolver
            .patch_avar2(compiled.bytes.as_ref().clone())
            .unwrap();
        let font = FontRef::new(&patched).unwrap();
        let fvar = font.fvar().unwrap();
        let avar = font.avar().unwrap();
        assert_eq!(avar.version().major, 2);
        assert!(avar.var_store().is_some());
        let mut out = [F2Dot14::ZERO; 1];
        fvar.user_to_normalized(Some(&avar), [(WEIGHT, Fixed::from_f64(700.0))], &mut out);
        assert!(
            (out[0].to_f64() - 0.75).abs() < 1e-3,
            "expected patched avar2 to remap Weight=700 to 0.75, got {}",
            out[0].to_f64()
        );
    }

    #[test]
    fn project_compile_emits_avar2_for_cross_axis_mappings() {
        use crate::font::model::designspace::{CanonicalLocation, CoordinateValue};
        use skrifa::raw::TableProvider as _;

        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/core/Core.designspace");
        let mut project = crate::font::project::Project::load(&path).unwrap();
        let weight_id = project.document_designspace().unwrap().axes()[0].id();
        project
            .add_cross_axis_mapping(
                Some("cap weight".into()),
                CanonicalLocation::from_coordinates(vec![(
                    weight_id,
                    CoordinateValue::Design(700.0),
                )]),
                CanonicalLocation::from_coordinates(vec![(
                    weight_id,
                    CoordinateValue::Design(550.0),
                )]),
            )
            .unwrap();
        let compiled = project.compile().unwrap();
        let font = FontRef::new(&compiled.bytes).unwrap();
        let fvar = font.fvar().unwrap();
        let avar = font.avar().unwrap();
        assert_eq!(avar.version().major, 2);
        assert!(avar.var_store().is_some());
        let mut out = [F2Dot14::ZERO; 1];
        fvar.user_to_normalized(Some(&avar), [(WEIGHT, Fixed::from_f64(700.0))], &mut out);
        assert!(
            (out[0].to_f64() - 0.5).abs() < 1e-3,
            "expected compiled avar2 to remap Weight=700 to 0.5, got {}",
            out[0].to_f64()
        );
    }
}
