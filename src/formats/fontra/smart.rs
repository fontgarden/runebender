// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Adapt Fontra local axes, pole sources and component locations to the UFO document.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use crate::font::model::smart_components::{
    SMART_COMPONENT_AXES_KEY, SMART_COMPONENT_POLE_KEY, SMART_COMPONENT_VALUES_KEY,
    SmartComponentAxes, SmartComponentPole,
};

const COMPONENT_ID: &str = "com.runebender.fontraComponentId";
const POLE_LAYER: &str = "com.runebender.fontraPole.";

pub(super) fn pole_name(index: usize) -> String {
    format!("{POLE_LAYER}{index}")
}

pub(super) fn native_pole<'a>(glyph: &'a Value, layer: &str) -> Option<(usize, &'a str)> {
    let index = layer.strip_prefix(POLE_LAYER)?.parse::<usize>().ok()?;
    Some((index, glyph["sources"].get(index)?["layerName"].as_str()?))
}

pub(super) fn at_local_default(glyph: &Value, source: &Value) -> bool {
    glyph["axes"].as_array().into_iter().flatten().all(|axis| {
        let Some(name) = axis["name"].as_str() else {
            return true;
        };
        source["location"][name]
            .as_f64()
            .is_none_or(|at| Some(at) == axis["defaultValue"].as_f64())
    })
}

fn axes(native: &Value) -> Option<SmartComponentAxes> {
    let axes = native.as_array()?;
    let mut declared = Vec::new();
    for axis in axes {
        let min = axis["minValue"].as_f64()?;
        let default = axis["defaultValue"].as_f64()?;
        let max = axis["maxValue"].as_f64()?;
        if !(min..=max).contains(&default) {
            return None;
        }
        let (bottom, top) = if default == max {
            (max, min)
        } else {
            (min, max)
        };
        let mut declaration = plist::Dictionary::new();
        declaration.insert("name".into(), axis["name"].as_str()?.into());
        declaration.insert("bottomValue".into(), bottom.into());
        declaration.insert("topValue".into(), top.into());
        if default != bottom {
            declaration.insert("defaultValue".into(), default.into());
        }
        declared.push(declaration.into());
    }
    SmartComponentAxes::from_plist(&plist::Value::Array(declared)).ok()
}

pub(super) fn import_axes(glyph: &Value, out: &mut norad::Glyph) {
    if let Some(axes) = axes(&glyph["axes"]) {
        axes.write_to_lib(&mut out.lib);
    }
}

pub(super) fn pole(glyph: &Value, source: &Value) -> Option<SmartComponentPole> {
    let axes = axes(&glyph["axes"])?;
    let mut values = plist::Dictionary::new();
    for axis in axes.axes() {
        let Some(at) = source["location"][axis.name()].as_f64() else {
            continue;
        };
        if at != axis.default_value() {
            let value = if at == axis.top_value() {
                2_i64.into()
            } else if at == axis.bottom_value() {
                1_i64.into()
            } else {
                let mut intermediate = plist::Dictionary::new();
                intermediate.insert("coordinate".into(), at.into());
                intermediate.into()
            };
            values.insert(axis.name().into(), value);
        }
    }
    if values.is_empty() {
        return None;
    }
    SmartComponentPole::from_plist(&values.into()).ok()
}

/// Merge edited axis bounds into their native records, retaining labels and custom data.
pub(super) fn edited_axes(
    original: &Value,
    edited: &norad::Glyph,
) -> Result<Option<Value>, String> {
    let before = axes(original);
    let after = edited
        .lib
        .get(SMART_COMPONENT_AXES_KEY)
        .map(SmartComponentAxes::from_plist)
        .transpose()
        .map_err(|e| e.to_string())?;
    if before == after {
        return Ok(None);
    }
    let mut result = Vec::new();
    for axis in after.iter().flat_map(SmartComponentAxes::axes) {
        let mut native = original
            .as_array()
            .into_iter()
            .flatten()
            .find(|a| a["name"].as_str() == Some(axis.name()))
            .cloned()
            .unwrap_or_else(|| json!({"name":axis.name()}));
        native["minValue"] = super::number(axis.bottom_value().min(axis.top_value()));
        native["maxValue"] = super::number(axis.bottom_value().max(axis.top_value()));
        native["defaultValue"] = super::number(axis.default_value());
        result.push(native);
    }
    Ok(Some(Value::Array(result)))
}

pub(super) fn write_pole(
    glyph: &mut Value,
    index: usize,
    edited: &norad::Glyph,
) -> Result<(), String> {
    let Some(value) = edited.lib.get(SMART_COMPONENT_POLE_KEY) else {
        return Ok(());
    };
    let pole = SmartComponentPole::from_plist(value).map_err(|e| e.to_string())?;
    let Some(axes) = axes(&glyph["axes"]) else {
        return Ok(());
    };
    for axis in axes.axes() {
        let at = pole.coordinate(axis);
        let loc = &mut glyph["sources"][index]["location"];
        if loc[axis.name()].as_f64().unwrap_or(axis.default_value()) != at {
            loc[axis.name()] = super::number(at);
        }
    }
    Ok(())
}

pub(super) fn import_locations(glyph: &Value, out: &mut norad::Glyph) -> Result<(), String> {
    let components = glyph["components"].as_array().into_iter().flatten();
    let mut entries = Vec::new();
    let mut has_values = false;
    for (native, component) in components.zip(&out.components) {
        let mut entry = plist::Dictionary::new();
        for (axis, at) in native["location"].as_object().into_iter().flatten() {
            let value = at
                .as_f64()
                .ok_or("Fontra component location must be numeric")?;
            entry.insert(axis.clone(), value.into());
            has_values = true;
        }
        if let Some(id) = component.identifier() {
            entry.insert(COMPONENT_ID.into(), id.as_str().into());
        }
        entries.push(entry.into());
    }
    if has_values {
        out.lib.insert(
            SMART_COMPONENT_VALUES_KEY.into(),
            plist::Value::Array(entries),
        );
    }
    Ok(())
}

pub(super) fn components(glyph: &norad::Glyph) -> Vec<Value> {
    let entries = glyph
        .lib
        .get(SMART_COMPONENT_VALUES_KEY)
        .and_then(plist::Value::as_array);
    let by_id: HashMap<_, _> = entries
        .into_iter()
        .flatten()
        .filter_map(|value| {
            let entry = value.as_dictionary()?;
            Some((entry.get(COMPONENT_ID)?.as_string()?, entry))
        })
        .collect();
    glyph
        .components
        .iter()
        .enumerate()
        .map(|(index, component)| {
            let mut native = super::super::metadata::lib_keys::read_fontra_component(component)
                .unwrap_or_else(|| json!({"name":component.base.as_str()}));
            let entry = component
                .identifier()
                .and_then(|id| by_id.get(id.as_str()).copied())
                .or_else(|| {
                    entries?
                        .get(index)?
                        .as_dictionary()
                        .filter(|entry| !entry.contains_key(COMPONENT_ID))
                });
            let location: Map<_, _> = entry
                .into_iter()
                .flatten()
                .filter_map(|(name, value)| {
                    let at = value
                        .as_real()
                        .or_else(|| value.as_signed_integer().map(|v| v as f64))?;
                    Some((name.clone(), super::number(at)))
                })
                .collect();
            if !location.is_empty() || native.get("location").is_some() {
                native["location"] = Value::Object(location);
            }
            let t = component.transform;
            if super::compose(&native["transformation"]).as_coeffs()
                != [
                    t.x_scale, t.xy_scale, t.yx_scale, t.y_scale, t.x_offset, t.y_offset,
                ]
            {
                native["transformation"] = super::decompose(t);
            }
            native
        })
        .collect()
}
