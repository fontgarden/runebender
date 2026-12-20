// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Order-preserving JSON serialization for `.fontra` files.
//!
//! `serde_json::Value` stores object maps in sorted order, which reorders keys across an entire
//! Fontra glyph file or `font-data.json` after a one-line edit.
//! This module captures the original key order of a parsed JSON document and serializes updated
//! `Value` trees in Fontra's exact `json.dumps(indent=0, ensure_ascii=False)` format while keeping
//! existing keys in their original order.

use std::collections::HashSet;
use std::fmt;

use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};

/// Recursive key-order skeleton captured from an existing JSON document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum JsonOrder {
    Object(Vec<(String, Self)>),
    Array(Vec<Self>),
    Other,
}

impl<'de> Deserialize<'de> for JsonOrder {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OrderVisitor;

        impl<'de> Visitor<'de> for OrderVisitor {
            type Value = JsonOrder;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_bool<E>(self, _v: bool) -> Result<Self::Value, E> {
                Ok(JsonOrder::Other)
            }

            fn visit_i64<E>(self, _v: i64) -> Result<Self::Value, E> {
                Ok(JsonOrder::Other)
            }

            fn visit_u64<E>(self, _v: u64) -> Result<Self::Value, E> {
                Ok(JsonOrder::Other)
            }

            fn visit_f64<E>(self, _v: f64) -> Result<Self::Value, E> {
                Ok(JsonOrder::Other)
            }

            fn visit_str<E>(self, _v: &str) -> Result<Self::Value, E> {
                Ok(JsonOrder::Other)
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(JsonOrder::Other)
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element::<JsonOrder>()? {
                    items.push(item);
                }
                Ok(JsonOrder::Array(items))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, JsonOrder>()? {
                    entries.push((key, value));
                }
                Ok(JsonOrder::Object(entries))
            }
        }

        deserializer.deserialize_any(OrderVisitor)
    }
}

/// Parse the key-order skeleton of `text`, returning `None` if `text` is not valid JSON.
pub(super) fn parse_order(text: &str) -> Option<JsonOrder> {
    serde_json::from_str(text).ok()
}

/// Canonical Fontra key priority used only for keys that did not exist in the original object.
const PREFERRED_KEY_ORDER: &[&str] = &[
    "name",
    "axes",
    "sources",
    "layers",
    "glyph",
    "xAdvance",
    "path",
    "contours",
    "points",
    "isClosed",
    "coordinates",
    "pointTypes",
    "contourInfo",
    "pointAttributes",
    "components",
    "anchors",
    "guidelines",
    "x",
    "y",
    "type",
    "smooth",
    "attrs",
    "transformation",
    "location",
    "locationBase",
    "layerName",
    "unitsPerEm",
    "fontInfo",
    "lineMetricsHorizontalLayout",
    "italicAngle",
    "customData",
];

fn preferred_rank(key: &str) -> usize {
    PREFERRED_KEY_ORDER
        .iter()
        .position(|candidate| *candidate == key)
        .unwrap_or(PREFERRED_KEY_ORDER.len())
}

/// Serialize `value` in Fontra's `json.dumps(indent=0, ensure_ascii=False)` format with a trailing
/// newline, preserving existing object key order from `order` wherever keys match.
pub(super) fn serialize_preserving(value: &Value, order: Option<&JsonOrder>) -> String {
    let mut out = String::new();
    write_value(value, order, &mut out);
    out.push('\n');
    out
}

fn write_value(value: &Value, order: Option<&JsonOrder>, out: &mut String) {
    match value {
        Value::Object(map) => write_object(map, order, out),
        Value::Array(items) => write_array(items, order, out),
        _ => {
            let encoded = serde_json::to_string(value).expect("JSON primitive serializes");
            out.push_str(&encoded);
        }
    }
}

fn write_object(map: &Map<String, Value>, order: Option<&JsonOrder>, out: &mut String) {
    if map.is_empty() {
        out.push_str("{}");
        return;
    }

    let mut ordered: Vec<(&str, &Value, Option<&JsonOrder>)> = Vec::with_capacity(map.len());
    let mut emitted: HashSet<&str> = HashSet::with_capacity(map.len());

    if let Some(JsonOrder::Object(entries)) = order {
        for (key, child_order) in entries {
            if let Some((map_key, value)) = map.get_key_value(key)
                && emitted.insert(map_key.as_str())
            {
                ordered.push((map_key.as_str(), value, Some(child_order)));
            }
        }
    }

    let mut extras: Vec<(&str, &Value)> = map
        .iter()
        .filter(|(key, _)| !emitted.contains(key.as_str()))
        .map(|(key, value)| (key.as_str(), value))
        .collect();
    extras.sort_by(|(left, _), (right, _)| {
        preferred_rank(left)
            .cmp(&preferred_rank(right))
            .then_with(|| left.cmp(right))
    });
    for (key, value) in extras {
        ordered.push((key, value, None));
    }

    out.push_str("{\n");
    for (index, (key, value, child_order)) in ordered.into_iter().enumerate() {
        if index > 0 {
            out.push_str(",\n");
        }
        let encoded_key = serde_json::to_string(key).expect("JSON key serializes");
        out.push_str(&encoded_key);
        out.push_str(": ");
        write_value(value, child_order, out);
    }
    out.push_str("\n}");
}

fn write_array(items: &[Value], order: Option<&JsonOrder>, out: &mut String) {
    if items.is_empty() {
        out.push_str("[]");
        return;
    }

    let child_orders = match order {
        Some(JsonOrder::Array(children)) => Some(children.as_slice()),
        _ => None,
    };

    out.push_str("[\n");
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push_str(",\n");
        }
        let child_order = child_orders.and_then(|children| children.get(index));
        write_value(item, child_order, out);
    }
    out.push_str("\n]");
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn preserves_non_alphabetical_key_order_on_single_field_edit() {
        let original = concat!(
            "{\n",
            "\"name\": \"A\",\n",
            "\"sources\": [\n",
            "{\n",
            "\"name\": \"Regular\",\n",
            "\"layerName\": \"public.default\"\n",
            "}\n",
            "],\n",
            "\"layers\": {\n",
            "\"public.default\": {\n",
            "\"glyph\": {\n",
            "\"xAdvance\": 500,\n",
            "\"path\": {\n",
            "\"contours\": []\n",
            "}\n",
            "}\n",
            "}\n",
            "}\n",
            "}\n",
        );
        let order = parse_order(original).expect("valid order");
        let mut value: Value = serde_json::from_str(original).expect("valid json");
        value["layers"]["public.default"]["glyph"]["xAdvance"] = json!(510);

        let rewritten = serialize_preserving(&value, Some(&order));
        assert_eq!(rewritten, original.replace("500", "510"));
    }
}
