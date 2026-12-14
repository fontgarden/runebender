// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Derive and materialize OpenType `STAT` axis values from variable-export settings.
//!
//! Mirrors the `glyphsLib` / `fontc` automatic and manual STAT derivation rules so variable fonts
//! authored with Glyphs variable export settings carry style-linked axis value records.

use std::collections::BTreeMap;

use fontir::ir::{AxisValueLabel, StatAxis, StaticMetadata};
use serde::{Deserialize, Serialize};
use write_fonts::types::Tag;

use super::super::model::designspace::{CanonicalAxis, CanonicalCompilerStructure};

/// Designspace lib key recording whether variable export derives a Glyphs-style STAT table.
pub(crate) const VARIABLE_STAT_EXPORT_KEY: &str = "com.runebender.stat.variableExport";
/// Instance lib key recording whether the instance is style-linked as Bold (`isBold`).
pub(crate) const INSTANCE_IS_BOLD_KEY: &str = "com.runebender.stat.isBold";
/// Instance lib key recording whether the instance is style-linked as Italic (`isItalic`).
pub(crate) const INSTANCE_IS_ITALIC_KEY: &str = "com.runebender.stat.isItalic";
/// Instance lib key listing axis tags whose STAT label is elidable.
pub(crate) const INSTANCE_ELIDABLE_AXES_KEY: &str = "com.runebender.stat.elidableAxes";
/// Instance lib key listing axis tags that opt into manual STAT mode (`Style Name as STAT entry`).
pub(crate) const INSTANCE_MANUAL_AXES_KEY: &str = "com.runebender.stat.manualAxes";
/// Compiler-only snapshot key carrying the derived STAT plan to `CompilerSource` and post-compile.
pub(crate) const STAT_PLAN_KEY: &str = "com.runebender.compiler.statPlan";

/// One STAT axis value record to materialize after compilation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct StatLabelPlan {
    pub(crate) name: String,
    pub(crate) value: f64,
    pub(crate) min_value: Option<f64>,
    pub(crate) max_value: Option<f64>,
    pub(crate) linked_value: Option<f64>,
    pub(crate) elidable: bool,
    pub(crate) older_sibling: bool,
}

/// One STAT design axis and its axis value records.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct StatAxisPlan {
    pub(crate) tag: String,
    pub(crate) name: String,
    pub(crate) labels: Vec<StatLabelPlan>,
}

/// Complete STAT table plan attached to a variable compiler snapshot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct StatPlan {
    pub(crate) axes: Vec<StatAxisPlan>,
    pub(crate) elided_fallback_name: Option<String>,
}

/// Attach a STAT plan to a compiler snapshot so `CompilerSource` feeds it to `fontir`.
pub(crate) fn attach_to_snapshot(
    plan: &StatPlan,
    font: &mut babelfont::Font,
) -> Result<(), String> {
    let encoded = serde_json::to_value(plan)
        .map_err(|error| format!("could not encode STAT plan: {error}"))?;
    font.format_specific.insert(STAT_PLAN_KEY.into(), encoded);
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct OrderedCoord(i64);

impl OrderedCoord {
    fn from_f64(value: f64) -> Self {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "OpenType user coordinates fit well within scaled i64 range"
        )]
        Self((value * 65_536.0).round() as i64)
    }

    fn to_f64(self) -> f64 {
        (self.0 as f64) / 65_536.0
    }
}

struct StatInstance {
    name: String,
    user_locations: Vec<OrderedCoord>,
    is_bold: bool,
    is_italic: bool,
    elidable: Vec<String>,
    manual: Vec<String>,
}

impl StatInstance {
    fn is_regular_italic(&self) -> bool {
        matches!(
            self.name.trim().to_ascii_lowercase().as_str(),
            "italic" | "regular italic"
        )
    }

    fn is_italic_style(&self) -> bool {
        self.is_italic || self.name.to_ascii_lowercase().contains("italic")
    }
}

fn lib_bool(lib: &plist::Dictionary, key: &str) -> bool {
    lib.get(key)
        .and_then(plist::Value::as_boolean)
        .unwrap_or(false)
}

fn lib_string_list(lib: &plist::Dictionary, key: &str) -> Vec<String> {
    lib.get(key)
        .and_then(plist::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(plist::Value::as_string)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn axis_ui_name(axis: &CanonicalAxis) -> String {
    axis.labels
        .iter()
        .find(|label| label.language == "en")
        .map(|label| label.value.clone())
        .unwrap_or_else(|| axis.coordinates.name.clone())
}

fn default_label_name(tag: &str) -> &'static str {
    if tag == "wdth" { "Normal" } else { "Regular" }
}

fn make_label(name: impl Into<String>, value: OrderedCoord, elidable: bool) -> StatLabelPlan {
    StatLabelPlan {
        name: name.into(),
        value: value.to_f64(),
        min_value: None,
        max_value: None,
        linked_value: None,
        elidable,
        older_sibling: false,
    }
}

fn at_default(instance: &StatInstance, axes: &[CanonicalAxis], skip: Option<usize>) -> bool {
    axes.iter().enumerate().all(|(axis_idx, axis)| {
        skip == Some(axis_idx)
            || instance
                .user_locations
                .get(axis_idx)
                .is_none_or(|loc| *loc == OrderedCoord::from_f64(axis.coordinates.default))
    })
}

fn strip_italic(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    let bytes = value.as_bytes();
    let mut out = String::with_capacity(value.len());
    let mut cursor = 0;
    while let Some(rel) = lower[cursor..].find("italic") {
        let match_start = cursor + rel;
        let match_end = match_start + "italic".len();
        let mut ws_start = match_start;
        while ws_start > cursor && bytes[ws_start - 1].is_ascii_whitespace() {
            ws_start -= 1;
        }
        let mut ws_end = match_end;
        while ws_end < bytes.len() && bytes[ws_end].is_ascii_whitespace() {
            ws_end += 1;
        }
        out.push_str(&value[cursor..ws_start]);
        out.push(' ');
        cursor = ws_end;
    }
    out.push_str(&value[cursor..]);
    out.trim().to_owned()
}

fn label_name(instance: &StatInstance, default: &str, regular: Option<&StatInstance>) -> String {
    let name = match regular {
        Some(regular) if std::ptr::eq(instance, regular) => String::new(),
        Some(_) => strip_italic(&instance.name),
        None => instance.name.clone(),
    };
    if name.is_empty() {
        default.to_owned()
    } else {
        name
    }
}

fn manual_labels(
    axes: &[CanonicalAxis],
    instances: &[StatInstance],
    regular: Option<&StatInstance>,
) -> Vec<StatAxisPlan> {
    axes.iter()
        .enumerate()
        .map(|(axis_idx, axis)| {
            let tag = axis.coordinates.tag.as_str();
            let mut labels = BTreeMap::new();
            for instance in instances {
                if !instance.manual.iter().any(|entry| entry == tag) {
                    continue;
                }
                let Some(&loc) = instance.user_locations.get(axis_idx) else {
                    continue;
                };
                labels.entry(loc).or_insert_with(|| {
                    let name = match regular {
                        Some(_) => {
                            Some(strip_italic(&instance.name)).filter(|name| !name.is_empty())
                        }
                        None => None,
                    }
                    .unwrap_or_else(|| instance.name.clone());
                    let elidable = instance.elidable.iter().any(|entry| entry == tag);
                    make_label(name, loc, elidable)
                });
            }
            StatAxisPlan {
                tag: axis.coordinates.tag.clone(),
                name: axis_ui_name(axis),
                labels: labels.into_values().collect(),
            }
        })
        .collect()
}

fn automatic_labels(
    axes: &[CanonicalAxis],
    instances: &[StatInstance],
    default_instance: Option<&StatInstance>,
    regular: Option<&StatInstance>,
) -> Vec<StatAxisPlan> {
    let first_varying = (0..axes.len()).find(|&axis_idx| {
        let mut locs = instances
            .iter()
            .filter_map(|instance| instance.user_locations.get(axis_idx).copied());
        locs.next()
            .is_some_and(|first| locs.any(|loc| loc != first))
    });

    let mut stat_axes: Vec<_> = axes
        .iter()
        .enumerate()
        .map(|(axis_idx, axis)| {
            let tag = axis.coordinates.tag.as_str();
            let default = default_label_name(tag);
            let default_coord = OrderedCoord::from_f64(axis.coordinates.default);
            let mut by_value: BTreeMap<OrderedCoord, Vec<&StatInstance>> = BTreeMap::new();
            for instance in instances {
                if let Some(&loc) = instance.user_locations.get(axis_idx) {
                    by_value.entry(loc).or_default().push(instance);
                }
            }

            let labels = by_value
                .into_iter()
                .map(|(loc, instances_at_loc)| {
                    let representative = if loc == default_coord {
                        match default_instance {
                            Some(instance) if first_varying == Some(axis_idx) => instance,
                            _ => return make_label(default, loc, true),
                        }
                    } else {
                        instances_at_loc
                            .iter()
                            .copied()
                            .find(|instance| at_default(instance, axes, Some(axis_idx)))
                            .unwrap_or(instances_at_loc[0])
                    };
                    let name = label_name(representative, default, regular);
                    let elidable =
                        name == default || representative.elidable.iter().any(|entry| entry == tag);
                    make_label(name, loc, elidable)
                })
                .collect();

            StatAxisPlan {
                tag: axis.coordinates.tag.clone(),
                name: axis_ui_name(axis),
                labels,
            }
        })
        .collect();

    for (axis_idx, axis) in axes.iter().enumerate() {
        if axis.coordinates.tag != "ital" {
            continue;
        }
        let default_coord = OrderedCoord::from_f64(axis.coordinates.default);
        let stat_axis = &mut stat_axes[axis_idx];
        if let Some(linked) = stat_axis
            .labels
            .iter()
            .map(|label| OrderedCoord::from_f64(label.value))
            .max()
            && linked != default_coord
            && let Some(label) = stat_axis
                .labels
                .iter_mut()
                .find(|label| OrderedCoord::from_f64(label.value) == default_coord)
        {
            label.linked_value = Some(linked.to_f64());
        }
    }

    stat_axes
}

fn link_bold(stat_axes: &mut [StatAxisPlan], axes: &[CanonicalAxis], instances: &[StatInstance]) {
    let Some(axis_idx) = axes.iter().position(|axis| axis.coordinates.tag == "wght") else {
        return;
    };
    let Some(bold) = instances
        .iter()
        .find(|instance| instance.is_bold)
        .and_then(|instance| instance.user_locations.get(axis_idx).copied())
    else {
        return;
    };
    if let Some(label) = stat_axes[axis_idx]
        .labels
        .iter_mut()
        .find(|label| label.elidable)
        && OrderedCoord::from_f64(label.value) != bold
    {
        label.linked_value = Some(bold.to_f64());
    }
}

fn synthetic_italic_axis(italic: bool) -> StatAxisPlan {
    let mut label = if italic {
        make_label("Italic", OrderedCoord::from_f64(1.0), false)
    } else {
        make_label("Roman", OrderedCoord::from_f64(0.0), true)
    };
    label.linked_value = (!italic).then_some(1.0);
    StatAxisPlan {
        tag: "ital".to_owned(),
        name: "Italic".to_owned(),
        labels: vec![label],
    }
}

/// Derive a Glyphs-compatible STAT plan from the canonical Designspace structure when enabled.
pub(super) fn derive_from_structure(structure: &CanonicalCompilerStructure) -> Option<StatPlan> {
    if !structure.variable_stat_export || structure.axes.is_empty() {
        return None;
    }
    let axes = &structure.axes;
    let instances: Vec<StatInstance> = structure
        .instances
        .iter()
        .map(|instance| {
            let user_locations = axes
                .iter()
                .map(|axis| {
                    let design = instance.location.design(axis);
                    OrderedCoord::from_f64(axis.coordinates.design_to_user(design))
                })
                .collect();
            StatInstance {
                name: instance.display_name().to_owned(),
                user_locations,
                is_bold: lib_bool(&instance.lib, INSTANCE_IS_BOLD_KEY),
                is_italic: lib_bool(&instance.lib, INSTANCE_IS_ITALIC_KEY),
                elidable: lib_string_list(&instance.lib, INSTANCE_ELIDABLE_AXES_KEY),
                manual: lib_string_list(&instance.lib, INSTANCE_MANUAL_AXES_KEY),
            }
        })
        .collect();

    let default_instance = instances
        .iter()
        .find(|instance| at_default(instance, axes, None));
    let italic = default_instance.is_some_and(StatInstance::is_italic_style);
    let has_ital = axes.iter().any(|axis| axis.coordinates.tag == "ital");
    let has_slnt = axes.iter().any(|axis| axis.coordinates.tag == "slnt");
    let regular = (!has_ital && !has_slnt)
        .then(|| {
            instances
                .iter()
                .find(|instance| instance.is_regular_italic())
        })
        .flatten();
    let manual = instances.iter().any(|instance| !instance.manual.is_empty());

    let mut stat_axes = if manual {
        manual_labels(axes, &instances, regular)
    } else {
        automatic_labels(axes, &instances, default_instance, regular)
    };
    link_bold(&mut stat_axes, axes, &instances);

    // Keep only labels inside each variable axis's user-space region.
    for (stat_axis, axis) in stat_axes.iter_mut().zip(axes.iter()) {
        let min = OrderedCoord::from_f64(axis.coordinates.min);
        let max = OrderedCoord::from_f64(axis.coordinates.max);
        stat_axis.labels.retain(|label| {
            let coord = OrderedCoord::from_f64(label.value);
            coord >= min && coord <= max
        });
    }

    if !has_ital {
        stat_axes.push(synthetic_italic_axis(italic));
    }

    Some(StatPlan {
        axes: stat_axes,
        elided_fallback_name: Some("Regular".to_owned()),
    })
}

/// Populate `StaticMetadata`'s native `fontir 2.0` STAT axes and elided fallback name so
/// `fontbe 2.0`'s `StatWork` emits the STAT table (while preserving FEA `table STAT` precedence).
pub(super) fn apply_to_metadata(
    plan: &StatPlan,
    metadata: &mut StaticMetadata,
) -> Result<(), fontir::error::Error> {
    if plan.axes.is_empty() {
        return Ok(());
    }
    let mut stat_axes = Vec::with_capacity(plan.axes.len());
    for axis in &plan.axes {
        let tag: Tag = axis.tag.parse().map_err(|_| {
            fontir::error::BadSource::custom("STAT", format!("invalid STAT axis tag {}", axis.tag))
        })?;
        let labels = axis
            .labels
            .iter()
            .map(|label| AxisValueLabel {
                name: label.name.clone(),
                value: label.value.into(),
                min_value: label.min_value.map(Into::into),
                max_value: label.max_value.map(Into::into),
                linked_value: label.linked_value.map(Into::into),
                elidable: label.elidable,
                older_sibling: label.older_sibling,
            })
            .collect();
        stat_axes.push(StatAxis {
            tag,
            name: axis.name.clone(),
            labels,
        });
    }
    metadata.set_stat(stat_axes, plan.elided_fallback_name.clone());
    Ok(())
}

#[cfg(test)]
mod tests {
    use skrifa::raw::{TableProvider as _, tables::stat::AxisValue};

    use super::strip_italic;
    use crate::font::{
        compiler::{CompiledFont, ExportCompileOptions},
        project::Project,
    };

    fn glyphs_variable_fixture(extra_instances: &str) -> String {
        format!(
            r#"{{
.formatVersion = 3;
axes = (
{{ name = Weight; tag = wght; }}
);
familyName = StatDemo;
fontMaster = (
{{
axesValues = (60);
id = m_light;
metricValues = ({{ pos = 750; }}, {{ pos = 700; }}, {{ pos = 500; }}, {{ pos = 0; }}, {{ pos = -250; }});
name = Light;
customParameters = ({{ name = "Axis Location"; value = ({{ Axis = Weight; Location = 300; }}); }});
}},
{{
axesValues = (220);
id = m_black;
metricValues = ({{ pos = 750; }}, {{ pos = 700; }}, {{ pos = 500; }}, {{ pos = 0; }}, {{ pos = -250; }});
name = Black;
customParameters = ({{ name = "Axis Location"; value = ({{ Axis = Weight; Location = 900; }}); }});
}}
);
glyphs = (
{{
glyphname = A;
layers = (
{{ layerId = m_light; width = 600; }},
{{ layerId = m_black; width = 700; }}
);
unicode = 65;
}}
);
instances = (
{{ axesValues = (60); name = Light; weightClass = 300; customParameters = ({{ name = "Axis Location"; value = ({{ Axis = Weight; Location = 300; }}); }}); }},
{{ axesValues = (90); name = Regular; weightClass = 400; customParameters = ({{ name = "Axis Location"; value = ({{ Axis = Weight; Location = 400; }}); }}); }},
{{ axesValues = (160); isBold = 1; name = Bold; weightClass = 700; customParameters = ({{ name = "Axis Location"; value = ({{ Axis = Weight; Location = 700; }}); }}); }},
{{ axesValues = (220); name = Black; weightClass = 900; customParameters = ({{ name = "Axis Location"; value = ({{ Axis = Weight; Location = 900; }}); }}); }}{extra_instances}
);
metrics = ({{ type = ascender; }}, {{ type = "cap height"; }}, {{ type = "x-height"; }}, {{ type = baseline; }}, {{ type = descender; }});
unitsPerEm = 1000;
}}"#
        )
    }

    fn compile_glyphs(source: &str) -> CompiledFont {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("StatDemo.glyphs");
        std::fs::write(&path, source).unwrap();
        let project = Project::load(&path).unwrap();
        CompiledFont::export(
            project.babelfont_snapshot().unwrap(),
            ExportCompileOptions::default(),
        )
        .unwrap()
    }

    #[test]
    fn strip_italic_matches_glyphslib_rules() {
        assert_eq!(strip_italic("Italic"), "");
        assert_eq!(strip_italic("Regular Italic"), "Regular");
        assert_eq!(strip_italic("Bold Italic"), "Bold");
        assert_eq!(strip_italic("Bold Italic Condensed"), "Bold Condensed");
        assert_eq!(strip_italic("SemiBoldItalic"), "SemiBold");
        assert_eq!(strip_italic("Regular"), "Regular");
    }

    #[test]
    fn variable_export_setting_emits_style_linked_stat_axis_values() {
        let compiled = compile_glyphs(&glyphs_variable_fixture(
            r#",
{ axesValues = (0); name = Regular; type = variable; }"#,
        ));
        let font = skrifa::FontRef::new(&compiled.bytes).unwrap();
        let stat = font.stat().unwrap();
        let name_table = font.name().unwrap();
        let name_for = |id| {
            name_table
                .name_record()
                .iter()
                .find(|record| record.name_id() == id)
                .unwrap()
                .string(name_table.string_data())
                .unwrap()
                .to_string()
        };

        let axes: Vec<_> = stat
            .design_axes()
            .unwrap()
            .iter()
            .map(|axis| (axis.axis_tag().to_string(), name_for(axis.axis_name_id())))
            .collect();
        assert_eq!(
            axes,
            vec![
                ("wght".to_owned(), "Weight".to_owned()),
                ("ital".to_owned(), "Italic".to_owned()),
            ]
        );

        let values = stat.offset_to_axis_values().unwrap().unwrap();
        let mut records = Vec::new();
        for value in values.axis_values().iter() {
            match value.unwrap() {
                AxisValue::Format1(v) => records.push((
                    v.axis_index(),
                    name_for(v.value_name_id()),
                    v.value().to_f64(),
                    v.flags().bits(),
                    None,
                )),
                AxisValue::Format3(v) => records.push((
                    v.axis_index(),
                    name_for(v.value_name_id()),
                    v.value().to_f64(),
                    v.flags().bits(),
                    Some(v.linked_value().to_f64()),
                )),
                AxisValue::Format2(_) | AxisValue::Format4(_) => {
                    panic!("unexpected STAT axis value format");
                }
            }
        }
        assert_eq!(
            records,
            vec![
                (0, "Light".to_owned(), 300.0, 0, None),
                (0, "Regular".to_owned(), 400.0, 2, Some(700.0)),
                (0, "Bold".to_owned(), 700.0, 0, None),
                (0, "Black".to_owned(), 900.0, 0, None),
                (1, "Roman".to_owned(), 0.0, 2, Some(1.0)),
            ]
        );
    }

    #[test]
    fn stat_axis_values_are_omitted_without_active_variable_export_setting() {
        let without_variable = compile_glyphs(&glyphs_variable_fixture(""));
        let font = skrifa::FontRef::new(&without_variable.bytes).unwrap();
        assert_eq!(font.stat().unwrap().axis_value_count(), 0);

        let disabled = compile_glyphs(&glyphs_variable_fixture(
            r#",
{ axesValues = (0); customParameters = ({ name = "Export STAT Table"; value = 0; }); name = Regular; type = variable; }"#,
        ));
        let font = skrifa::FontRef::new(&disabled.bytes).unwrap();
        assert_eq!(font.stat().unwrap().axis_value_count(), 0);
    }

    #[test]
    fn paired_roman_and_italic_sources_emit_matching_stat_and_italic_angle() {
        let roman = compile_glyphs(&glyphs_variable_fixture(
            r#",
{ axesValues = (0); name = Regular; type = variable; }"#,
        ));
        let italic_source = r#"{
.formatVersion = 3;
axes = (
{ name = Weight; tag = wght; }
);
familyName = StatDemo;
fontMaster = (
{
axesValues = (60);
id = m_light_it;
metricValues = ({ pos = 750; }, { pos = 700; }, { pos = 500; }, { pos = 0; }, { pos = -250; }, { pos = -11; });
name = "Light Italic";
customParameters = ({ name = "Axis Location"; value = ({ Axis = Weight; Location = 300; }); });
},
{
axesValues = (220);
id = m_black_it;
metricValues = ({ pos = 750; }, { pos = 700; }, { pos = 500; }, { pos = 0; }, { pos = -250; }, { pos = -11; });
name = "Black Italic";
customParameters = ({ name = "Axis Location"; value = ({ Axis = Weight; Location = 900; }); });
}
);
glyphs = (
{
glyphname = A;
layers = (
{ layerId = m_light_it; width = 600; },
{ layerId = m_black_it; width = 700; }
);
unicode = 65;
}
);
instances = (
{ axesValues = (60); isItalic = 1; name = "Light Italic"; weightClass = 300; customParameters = ({ name = "Axis Location"; value = ({ Axis = Weight; Location = 300; }); }); },
{ axesValues = (90); isItalic = 1; name = Italic; weightClass = 400; customParameters = ({ name = "Axis Location"; value = ({ Axis = Weight; Location = 400; }); }); },
{ axesValues = (160); isBold = 1; isItalic = 1; name = "Bold Italic"; weightClass = 700; customParameters = ({ name = "Axis Location"; value = ({ Axis = Weight; Location = 700; }); }); },
{ axesValues = (220); isItalic = 1; name = "Black Italic"; weightClass = 900; customParameters = ({ name = "Axis Location"; value = ({ Axis = Weight; Location = 900; }); }); },
{ axesValues = (0); name = Italic; type = variable; }
);
metrics = ({ type = ascender; }, { type = "cap height"; }, { type = "x-height"; }, { type = baseline; }, { type = descender; }, { type = "italic angle"; });
unitsPerEm = 1000;
}"#;
        let italic = compile_glyphs(italic_source);

        let read_stat = |bytes: &[u8]| {
            let font = skrifa::FontRef::new(bytes).unwrap();
            let stat = font.stat().unwrap();
            let name_table = font.name().unwrap();
            let name_for = |id| {
                name_table
                    .name_record()
                    .iter()
                    .find(|record| record.name_id() == id)
                    .unwrap()
                    .string(name_table.string_data())
                    .unwrap()
                    .to_string()
            };
            let values = stat.offset_to_axis_values().unwrap().unwrap();
            let records: Vec<_> = values
                .axis_values()
                .iter()
                .map(|value| match value.unwrap() {
                    AxisValue::Format1(v) => (
                        v.axis_index(),
                        name_for(v.value_name_id()),
                        v.value().to_f64(),
                        v.flags().bits(),
                        None,
                    ),
                    AxisValue::Format3(v) => (
                        v.axis_index(),
                        name_for(v.value_name_id()),
                        v.value().to_f64(),
                        v.flags().bits(),
                        Some(v.linked_value().to_f64()),
                    ),
                    AxisValue::Format2(_) | AxisValue::Format4(_) => {
                        panic!("unexpected STAT axis value format");
                    }
                })
                .collect();
            let italic_angle = font.post().unwrap().italic_angle().to_f64();
            (records, italic_angle)
        };

        let (roman_records, roman_angle) = read_stat(&roman.bytes);
        let (italic_records, italic_angle) = read_stat(&italic.bytes);

        assert_eq!(roman_angle, 0.0);
        assert_eq!(italic_angle, -11.0);
        assert_eq!(
            roman_records,
            vec![
                (0, "Light".to_owned(), 300.0, 0, None),
                (0, "Regular".to_owned(), 400.0, 2, Some(700.0)),
                (0, "Bold".to_owned(), 700.0, 0, None),
                (0, "Black".to_owned(), 900.0, 0, None),
                (1, "Roman".to_owned(), 0.0, 2, Some(1.0)),
            ]
        );
        assert_eq!(
            italic_records,
            vec![
                (0, "Light".to_owned(), 300.0, 0, None),
                (0, "Regular".to_owned(), 400.0, 2, Some(700.0)),
                (0, "Bold".to_owned(), 700.0, 0, None),
                (0, "Black".to_owned(), 900.0, 0, None),
                (1, "Italic".to_owned(), 1.0, 0, None),
            ]
        );
    }
}
