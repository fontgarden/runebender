// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Fontra `.fontra` folders.
//!
//! [`to_ufo_files`] converts a folder to UFO sources and a designspace for the editor to open.
//! [`write_back`] merges a saved working copy into a copy of the original folder: changed glyph
//! layers, the glyph set and Unicode values, kerning, feature text and line metrics.
//! A glyph file whose drawings did not change keeps its original text.
//! Width and anchor edits retain native contour data, and a moved named anchor keeps its other fields.
//! The original import inventory distinguishes skipped glyphs from deliberate deletions.
//!
//! Read: continuous axes and their mappings, full font sources, outlines, components, anchors,
//! advance widths, kerning groups and values, and feature text.
//! A source's sub-layers (`<layer>^<name>`) are read and written as UFO layers named `<name>`.
//! Component locations and glyph-local axes with endpoint and intermediate pole sources enter the editable model.
//! Other sparse and intermediate sources stay in the native folder.
//! They stay in the folder on write-back and are reported as warnings when the folder opens.
//! The folder layout follows Fontra's own backend, `fontra/backends/fontra.py`.
//!
//! babelfont-rs has a Fontra loader, but at the pinned revision it reads no outlines and
//! reads kerning and locations from the wrong places, so this module does not use it.
//!
//! # Known gaps
//!
//! Basic alpha support; see also the shared gaps in [`super::foreign`].
//!
//! - Discrete axes open at their default value only, and sources at other values are skipped.
//!   Cross-axis mappings are ignored.
//! - Only the `kern` kerning table is read. Kerning groups come from the first source and
//!   other UFO groups are dropped.
//! - Feature text comes from the first source only. Conditional substitutions are not read.
//! - Axis definitions edited in Runebender are not written back to `font-data.json`; font info,
//!   units per em, source names, line metrics, and italic angles are merged in place.
//! - Background images and the glyph-info columns after the code points are kept as they
//!   were, but they cannot be edited.
//! - Written folders have not yet been opened in Fontra itself.

mod json_order;
mod smart;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use kurbo::Affine;
use serde_json::{Value, json};

use super::foreign::{WorkingSource, close, same_anchors, same_shapes};
use super::glyphs_import::{ConversionResult, ConvertedFile};
use crate::outline::glyph_paths::round_units;

const FONT_DATA: &str = "font-data.json";
const GLYPH_INFO: &str = "glyph-info.csv";
const KERNING: &str = "kerning.csv";
const FEATURES: &str = "features.txt";
const GLYPHS: &str = "glyphs";
const KERN: &str = "kern";

/// A value in the single precision a designspace stores.
#[expect(
    clippy::cast_possible_truncation,
    reason = "norad stores designspace locations as single-precision floats"
)]
fn narrow(value: f64) -> f32 {
    value as f32
}

/// A continuous font axis, in user coordinates with its map to design coordinates.
struct Axis {
    name: String,
    tag: String,
    minimum: f64,
    default: f64,
    maximum: f64,
    hidden: bool,
    /// `[user, design]` pairs.
    mapping: Vec<(f64, f64)>,
}

impl Axis {
    fn to_design(&self, user: f64) -> f64 {
        piecewise(&self.mapping, user)
    }
}

/// Map `value` through sorted `(input, output)` pairs, linearly between them.
fn piecewise(mapping: &[(f64, f64)], value: f64) -> f64 {
    let Some(first) = mapping.first() else {
        return value;
    };
    if value <= first.0 {
        return first.1 + (value - first.0);
    }
    for pair in mapping.windows(2) {
        let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
        if value <= x1 {
            let span = x1 - x0;
            return if span.abs() < f64::EPSILON {
                y0
            } else {
                y0 + (value - x0) / span * (y1 - y0)
            };
        }
    }
    let last = mapping[mapping.len() - 1];
    last.1 + (value - last.0)
}

/// A full font source: its identifier, display name and design location by axis name.
struct FontSource {
    id: String,
    name: String,
    location: BTreeMap<String, f64>,
}

/// What `font-data.json` says, read loosely so unknown keys survive a write-back.
struct FontData {
    data: Value,
    order: Option<json_order::JsonOrder>,
    units_per_em: f64,
    axes: Vec<Axis>,
    /// Discrete axes and their default values; only sources at the default are read.
    fixed: Vec<(String, f64)>,
    sources: Vec<FontSource>,
    warnings: Vec<String>,
}

impl FontData {
    fn read(folder: &Path) -> Result<Self, String> {
        let path = folder.join(FONT_DATA);
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let data: Value =
            serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
        let order_tree = json_order::parse_order(&text);
        let order: SourceOrder =
            serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
        let mut warnings = Vec::new();
        let units_per_em = data["unitsPerEm"].as_f64().unwrap_or(1000.0);
        let mut axes = Vec::new();
        let mut fixed = Vec::new();
        for axis in data["axes"]["axes"].as_array().into_iter().flatten() {
            let name = axis["name"]
                .as_str()
                .ok_or("axis without a name")?
                .to_owned();
            if axis.get("values").is_some() {
                let default = axis["defaultValue"].as_f64().unwrap_or_default();
                warnings.push(format!(
                    "discrete axis {name}: only sources at its default value {default} are read"
                ));
                fixed.push((name, default));
                continue;
            }
            let number = |key: &str| {
                axis[key]
                    .as_f64()
                    .ok_or_else(|| format!("axis {name} needs {key}"))
            };
            let mut mapping: Vec<(f64, f64)> = axis["mapping"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|pair| Some((pair[0].as_f64()?, pair[1].as_f64()?)))
                .collect();
            mapping.sort_by(|a, b| a.0.total_cmp(&b.0));
            axes.push(Axis {
                tag: axis["tag"].as_str().unwrap_or(&name).to_owned(),
                minimum: number("minValue")?,
                default: number("defaultValue")?,
                maximum: number("maxValue")?,
                hidden: axis["hidden"].as_bool().unwrap_or(false),
                mapping,
                name,
            });
        }
        if data["axes"]["mappings"]
            .as_array()
            .is_some_and(|mappings| !mappings.is_empty())
        {
            warnings.push("cross-axis mappings are not read".into());
        }
        let default_location: BTreeMap<String, f64> = axes
            .iter()
            .map(|axis| (axis.name.clone(), axis.to_design(axis.default)))
            .collect();
        let mut sources = Vec::new();
        for (id, source) in data["sources"].as_object().into_iter().flatten() {
            if source["isSparse"].as_bool().unwrap_or(false) {
                warnings.push(format!("sparse source {id} is not read"));
                continue;
            }
            if !at_fixed_defaults(&fixed, &source["location"]) {
                warnings.push(format!(
                    "source {id} is off a discrete axis default and is not read"
                ));
                continue;
            }
            let mut location = default_location.clone();
            for (axis, value) in source["location"].as_object().into_iter().flatten() {
                if let (Some(slot), Some(value)) = (location.get_mut(axis), value.as_f64()) {
                    *slot = value;
                }
            }
            sources.push(FontSource {
                id: id.clone(),
                name: source["name"].as_str().unwrap_or(id).to_owned(),
                location,
            });
        }
        sources.sort_by_key(|source| order.sources.iter().position(|id| *id == source.id));
        if sources.is_empty() {
            // Older folders keep sources only in glyphs; the default location stands in.
            sources.push(FontSource {
                id: String::new(),
                name: "Regular".into(),
                location: default_location,
            });
        }
        Ok(Self {
            data,
            order: order_tree,
            units_per_em,
            axes,
            fixed,
            sources,
            warnings,
        })
    }

    fn full_location(&self, location: &Value) -> BTreeMap<String, f64> {
        self.axes
            .iter()
            .map(|axis| {
                let value = location[&axis.name]
                    .as_f64()
                    .unwrap_or_else(|| axis.to_design(axis.default));
                (axis.name.clone(), value)
            })
            .collect()
    }

    /// The layer name of the glyph source drawn at `source`, if the glyph has one.
    fn layer_for<'a>(&self, glyph: &'a Value, source: &FontSource) -> Option<&'a str> {
        let sources = glyph["sources"].as_array()?;
        let active = || {
            sources.iter().filter(|s| {
                !s["inactive"].as_bool().unwrap_or(false) && smart::at_local_default(glyph, s)
            })
        };
        if !source.id.is_empty()
            && let Some(found) = active().find(|s| s["locationBase"].as_str() == Some(&source.id))
        {
            return found["layerName"].as_str();
        }
        active()
            .find(|s| {
                s["locationBase"].as_str().is_none()
                    && at_fixed_defaults(&self.fixed, &s["location"])
                    && same_location(&self.full_location(&s["location"]), &source.location)
            })
            .and_then(|s| s["layerName"].as_str())
    }
}

/// Whether a location sits at every discrete axis's default, a missing axis counting as there.
fn at_fixed_defaults(fixed: &[(String, f64)], location: &Value) -> bool {
    fixed.iter().all(|(axis, default)| {
        location[axis]
            .as_f64()
            .is_none_or(|value| (value - default).abs() < 1e-6)
    })
}

/// The source identifiers in file order, which `Value` does not keep.
#[derive(serde::Deserialize)]
struct SourceOrder {
    #[serde(default, deserialize_with = "keys_in_order")]
    sources: Vec<String>,
}

fn keys_in_order<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    struct Keys;
    impl<'de> serde::de::Visitor<'de> for Keys {
        type Value = Vec<String>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("an object")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            let mut keys = Vec::new();
            while let Some((key, serde::de::IgnoredAny)) = map.next_entry::<String, _>()? {
                keys.push(key);
            }
            Ok(keys)
        }
    }
    deserializer.deserialize_map(Keys)
}

fn same_location(a: &BTreeMap<String, f64>, b: &BTreeMap<String, f64>) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|((k, x), (l, y))| k == l && (x - y).abs() < 1e-6)
}

fn read_json_with_order(path: &Path) -> Result<(Value, Option<json_order::JsonOrder>), String> {
    let text =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let value =
        serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok((value, json_order::parse_order(&text)))
}

#[cfg(test)]
fn read_json(path: &Path) -> Result<Value, String> {
    read_json_with_order(path).map(|(value, _)| value)
}

/// Serialize the way Fontra does: `json.dumps(indent=0, ensure_ascii=False)` and a newline.
#[cfg(test)]
fn fontra_json(value: &Value) -> String {
    json_order::serialize_preserving(value, None)
}

/// A whole number as an integer, so files read `500` rather than `500.0`.
fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        json!(round_units(value))
    } else {
        json!(value)
    }
}

/// The glyph map: glyph names in file order with their code points, and the rest of each row.
struct GlyphInfo {
    header: Vec<String>,
    rows: Vec<(String, Vec<char>, Vec<String>)>,
}

impl GlyphInfo {
    fn read(folder: &Path) -> Result<Self, String> {
        let path = folder.join(GLYPH_INFO);
        let mut reader = csv::ReaderBuilder::new()
            .delimiter(b';')
            .has_headers(false)
            .flexible(true)
            .from_path(&path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let mut records = reader.records();
        let header: Vec<String> = match records.next() {
            Some(record) => record
                .map_err(|error| format!("{}: {error}", path.display()))?
                .iter()
                .map(str::to_owned)
                .collect(),
            None => vec!["glyph name".into(), "code points".into()],
        };
        let mut rows = Vec::new();
        for record in records {
            let record = record.map_err(|error| format!("{}: {error}", path.display()))?;
            let mut cells = record.iter();
            let Some(name) = cells.next().filter(|name| !name.is_empty()) else {
                continue;
            };
            let codepoints = cells
                .next()
                .unwrap_or_default()
                .split(',')
                .filter_map(|cell| {
                    let hex = cell.trim().trim_start_matches("U+");
                    u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                })
                .collect();
            rows.push((
                name.to_owned(),
                codepoints,
                cells.map(str::to_owned).collect(),
            ));
        }
        Ok(Self { header, rows })
    }
}

/// Every glyph file in the folder, by glyph name: its path, contents, and original JSON key order.
type GlyphFileMap = BTreeMap<String, (std::path::PathBuf, Value, Option<json_order::JsonOrder>)>;

fn read_glyph_files(folder: &Path) -> Result<GlyphFileMap, String> {
    let mut glyphs = BTreeMap::new();
    let directory = folder.join(GLYPHS);
    let Ok(entries) = std::fs::read_dir(&directory) else {
        return Ok(glyphs);
    };
    for entry in entries {
        let path = entry
            .map_err(|error| format!("{}: {error}", directory.display()))?
            .path();
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        if !std::fs::symlink_metadata(&path)
            .map_err(|e| e.to_string())?
            .is_file()
        {
            return Err(format!("expected a regular glyph file: {}", path.display()));
        }
        let (glyph, order) = read_json_with_order(&path)?;
        let name = glyph["name"].as_str().map_or_else(
            || file_name_to_string(&path.file_stem().unwrap_or_default().to_string_lossy()),
            str::to_owned,
        );
        glyphs.insert(name, (path, glyph, order));
    }
    Ok(glyphs)
}

/// Fontra's glyph file name: the name with reserved characters escaped, then `^` and a code
/// that records which letters are capitals, so names differing only in case differ on disk.
pub fn string_to_file_name(name: &str) -> String {
    const RESERVED: &str = " \"%*+/:<>?[\\]|^";
    const RESERVED_NAMES: [&str; 12] = [
        "con", "prn", "aux", "clock$", "nul", "com1", "lpt1", "lpt2", "lpt3", "com2", "com3",
        "com4",
    ];
    const BASE32: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUV";
    let chars: Vec<char> = name.chars().collect();
    let mut digits: Vec<usize> = chars
        .chunks(5)
        .map(|chunk| {
            chunk
                .iter()
                .enumerate()
                .filter(|(_, c)| c.is_uppercase())
                .map(|(bit, _)| 1 << bit)
                .sum()
        })
        .collect();
    while digits.last() == Some(&0) {
        digits.pop();
    }
    let mut file: String = chars
        .iter()
        .map(|&c| {
            if RESERVED.contains(c) || u32::from(c) < 32 || u32::from(c) == 0x7F {
                format!("%{:02X}", u32::from(c))
            } else {
                c.to_string()
            }
        })
        .collect();
    if let Some(rest) = file.strip_prefix('.') {
        file = format!("%2E{rest}");
    } else if let Some((base, rest)) = file.split_once('.')
        && RESERVED_NAMES.contains(&base.to_lowercase().as_str())
    {
        file = format!("{base}%2E{rest}");
    }
    if digits.is_empty() && RESERVED_NAMES.contains(&file.to_lowercase().as_str()) {
        digits.push(0);
    }
    if !digits.is_empty() {
        file.push('^');
        file.extend(digits.iter().map(|&digit| char::from(BASE32[digit])));
    }
    file
}

fn file_name_to_string(file_name: &str) -> String {
    let escaped = file_name.split('^').next().unwrap_or_default();
    let mut out = String::new();
    let mut rest = escaped;
    while let Some(index) = rest.find('%') {
        out.push_str(&rest[..index]);
        let code = rest
            .get(index + 1..index + 3)
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match code {
            Some(byte) => {
                out.push(char::from(byte));
                rest = &rest[index + 3..];
            }
            None => {
                out.push('%');
                rest = &rest[index + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    On,
    Cubic,
    Quad,
}

/// A layer's contours as `(x, y, kind, smooth)` points, from either path encoding.
/// A point as `(x, y, kind, smooth)`.
type ContourPoint = (f64, f64, Kind, bool);

fn read_contours(path: &Value) -> Vec<(Vec<ContourPoint>, bool)> {
    if let Some(contours) = path["contours"].as_array() {
        return contours
            .iter()
            .map(|contour| {
                let points = contour["points"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|point| {
                        let kind = match point["type"].as_str() {
                            Some("cubic") => Kind::Cubic,
                            Some("quad") => Kind::Quad,
                            _ => Kind::On,
                        };
                        (
                            point["x"].as_f64().unwrap_or_default(),
                            point["y"].as_f64().unwrap_or_default(),
                            kind,
                            point["smooth"].as_bool().unwrap_or(false),
                        )
                    })
                    .collect();
                (points, contour["isClosed"].as_bool().unwrap_or(false))
            })
            .collect();
    }
    let coordinates: Vec<f64> = path["coordinates"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_f64)
        .collect();
    let types: Vec<i64> = path["pointTypes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect();
    let mut start = 0;
    let mut contours = Vec::new();
    for info in path["contourInfo"].as_array().into_iter().flatten() {
        let Some(end) = info["endPoint"]
            .as_u64()
            .and_then(|end| usize::try_from(end).ok())
        else {
            continue;
        };
        // The file names the end point; it cannot pass the points that exist.
        let end = end.min(types.len().saturating_sub(1));
        if end < start {
            continue;
        }
        let points = (start..=end)
            .filter_map(|index| {
                let kind = match types.get(index)? & 0x07 {
                    1 => Kind::Quad,
                    2 => Kind::Cubic,
                    _ => Kind::On,
                };
                Some((
                    *coordinates.get(2 * index)?,
                    *coordinates.get(2 * index + 1)?,
                    kind,
                    types[index] & 0x08 != 0,
                ))
            })
            .collect();
        contours.push((points, info["isClosed"].as_bool().unwrap_or(false)));
        start = end + 1;
    }
    contours
}

/// Fontra's decomposed transform, composed as fontTools' `DecomposedTransform.toTransform`.
fn compose(transformation: &Value) -> Affine {
    crate::font::model::smart_components::FontraTransform::read(transformation).affine()
}

/// The inverse of [`compose`], as fontTools' `DecomposedTransform.fromTransform`.
fn decompose(transform: norad::AffineTransform) -> Value {
    let (mut a, mut b, c, d) = (
        transform.x_scale,
        transform.xy_scale,
        transform.yx_scale,
        transform.y_scale,
    );
    let flip = if a < 0.0 { -1.0 } else { 1.0 };
    a *= flip;
    b *= flip;
    let delta = a * d - b * c;
    let (mut rotation, mut scale_x, mut scale_y, mut skew_x, mut skew_y) =
        (0.0, 0.0, 0.0, 0.0, 0.0);
    if a != 0.0 || b != 0.0 {
        let r = a.hypot(b);
        rotation = if b >= 0.0 {
            (a / r).acos()
        } else {
            -(a / r).acos()
        };
        scale_x = r;
        scale_y = delta / r;
        skew_x = ((a * c + b * d) / (r * r)).atan();
    } else if c != 0.0 || d != 0.0 {
        let s = c.hypot(d);
        rotation = std::f64::consts::FRAC_PI_2
            - if d >= 0.0 {
                (-c / s).acos()
            } else {
                -(c / s).acos()
            };
        scale_x = delta / s;
        scale_y = s;
        skew_y = ((a * c + b * d) / (s * s)).atan();
    }
    json!({
        "translateX": number(transform.x_offset),
        "translateY": number(transform.y_offset),
        "rotation": number(rotation.to_degrees()),
        "scaleX": number(scale_x * flip),
        "scaleY": number(scale_y),
        "skewX": number(skew_x.to_degrees() * flip),
        "skewY": number(skew_y.to_degrees()),
        "tCenterX": 0,
        "tCenterY": 0,
    })
}

/// A Fontra static glyph as a UFO glyph.
/// The name of a sub-layer of the source layer `layer`: Fontra stores a source's extra layers
/// under `<layer>^<name>`.
fn sub_layer_name<'a>(key: &'a str, layer: &str) -> Option<&'a str> {
    key.strip_prefix(layer)?
        .strip_prefix('^')
        .filter(|name| !name.is_empty())
}

fn fontra_point_id(contour_index: usize, point_index: usize) -> Option<norad::Identifier> {
    norad::Identifier::new(&format!("fontra-c{contour_index}-p{point_index}")).ok()
}

fn parse_fontra_point_id(identifier: &str) -> Option<(usize, usize)> {
    let rest = identifier.strip_prefix("fontra-c")?;
    let (contour, point) = rest.split_once("-p")?;
    Some((contour.parse().ok()?, point.parse().ok()?))
}

fn read_layer(
    name: &str,
    glyph: &Value,
    codepoints: &[char],
    _warnings: &mut Vec<String>,
) -> Result<norad::Glyph, String> {
    let mut out = norad::Glyph::new(name);
    out.width = glyph["xAdvance"].as_f64().unwrap_or_default();
    out.codepoints = codepoints.iter().copied().collect();
    for (contour_index, (points, closed)) in read_contours(&glyph["path"]).into_iter().enumerate() {
        let count = points.len();
        let contour: Vec<norad::ContourPoint> = points
            .iter()
            .enumerate()
            .map(|(index, &(x, y, kind, smooth))| {
                let typ = match kind {
                    Kind::Cubic | Kind::Quad => norad::PointType::OffCurve,
                    Kind::On if !closed && index == 0 => norad::PointType::Move,
                    Kind::On => match points[(index + count - 1) % count].2 {
                        Kind::Cubic => norad::PointType::Curve,
                        Kind::Quad => norad::PointType::QCurve,
                        Kind::On => norad::PointType::Line,
                    },
                };
                norad::ContourPoint::new(
                    x,
                    y,
                    typ,
                    smooth,
                    None,
                    fontra_point_id(contour_index, index),
                )
            })
            .collect();
        if !contour.is_empty() {
            out.contours.push(norad::Contour::new(contour, None));
        }
    }
    for component in glyph["components"].as_array().into_iter().flatten() {
        let base = component["name"].as_str().unwrap_or_default();
        let c = compose(&component["transformation"]).as_coeffs();
        let mut imported = norad::Component::new(
            norad::Name::new(base).map_err(|error| format!("{name}: component {base}: {error}"))?,
            norad::AffineTransform {
                x_scale: c[0],
                xy_scale: c[1],
                yx_scale: c[2],
                y_scale: c[3],
                x_offset: c[4],
                y_offset: c[5],
            },
            Some(norad::Identifier::from_uuidv4()),
        );
        super::metadata::lib_keys::write_fontra_component(&mut imported, component);
        out.components.push(imported);
    }
    for anchor in glyph["anchors"].as_array().into_iter().flatten() {
        let anchor_name = anchor["name"]
            .as_str()
            .map(norad::Name::new)
            .transpose()
            .map_err(|error| format!("{name}: anchor: {error}"))?;
        out.anchors.push(norad::Anchor::new(
            anchor["x"].as_f64().unwrap_or_default(),
            anchor["y"].as_f64().unwrap_or_default(),
            anchor_name,
            None,
            None,
        ));
    }
    smart::import_locations(glyph, &mut out)?;
    Ok(out)
}

fn off_curve_kind(points: &[norad::ContourPoint], closed: bool, index: usize) -> Kind {
    let count = points.len();
    let next_on = (1..=count)
        .map(|step| index + step)
        .filter(|&at| closed || at < count)
        .map(|at| &points[at % count])
        .find(|point| point.typ != norad::PointType::OffCurve)
        .map(|point| point.typ);
    match next_on {
        Some(norad::PointType::QCurve) | None => Kind::Quad,
        _ => Kind::Cubic,
    }
}

fn is_packed_path(original_path: &Value) -> bool {
    original_path.get("contours").is_none()
        && (original_path.get("coordinates").is_some()
            || original_path.get("pointTypes").is_some()
            || original_path.get("contourInfo").is_some())
}

fn write_packed_path(original_path: &Value, glyph: &norad::Glyph) -> Value {
    let orig_contour_info = original_path
        .get("contourInfo")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let orig_attrs = original_path
        .get("pointAttributes")
        .and_then(Value::as_array)
        .map(Vec::as_slice);
    let mut flat_offsets: Vec<(usize, usize)> = Vec::with_capacity(orig_contour_info.len());
    let mut start = 0_usize;
    for info in orig_contour_info {
        let Some(end) = info["endPoint"]
            .as_u64()
            .and_then(|end| usize::try_from(end).ok())
        else {
            flat_offsets.push((start, 0));
            continue;
        };
        if end < start {
            flat_offsets.push((start, 0));
            continue;
        }
        flat_offsets.push((start, end - start + 1));
        start = end + 1;
    }

    let mut coordinates: Vec<Value> = Vec::new();
    let mut point_types: Vec<Value> = Vec::new();
    let mut contour_info: Vec<Value> = Vec::new();
    let mut point_attributes: Vec<Value> = Vec::new();
    let mut any_attrs = false;
    let mut flat_index = 0_usize;

    for contour in &glyph.contours {
        let points = &contour.points;
        if points.is_empty() {
            continue;
        }
        let closed = points
            .first()
            .is_some_and(|point| point.typ != norad::PointType::Move);
        let source_contour = points
            .iter()
            .find_map(|point| parse_fontra_point_id(point.identifier()?.as_str()).map(|(c, _)| c));
        for (index, point) in points.iter().enumerate() {
            coordinates.push(number(point.x));
            coordinates.push(number(point.y));
            let flags = if point.typ == norad::PointType::OffCurve {
                match off_curve_kind(points, closed, index) {
                    Kind::Quad => 1_i64,
                    Kind::Cubic | Kind::On => 2_i64,
                }
            } else if point.smooth {
                0x08_i64
            } else {
                0_i64
            };
            point_types.push(json!(flags));
            let preserved_attr = point
                .identifier()
                .and_then(|id| parse_fontra_point_id(id.as_str()))
                .and_then(|(ci, pi)| {
                    let &(offset, len) = flat_offsets.get(ci)?;
                    (pi < len)
                        .then(|| orig_attrs.and_then(|attrs| attrs.get(offset + pi)).cloned())
                        .flatten()
                })
                .unwrap_or(Value::Null);
            if !preserved_attr.is_null() {
                any_attrs = true;
            }
            point_attributes.push(preserved_attr);
            flat_index += 1;
        }
        let mut info_obj = source_contour
            .and_then(|ci| orig_contour_info.get(ci))
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        info_obj.insert("endPoint".into(), json!(flat_index - 1));
        info_obj.insert("isClosed".into(), closed.into());
        contour_info.push(Value::Object(info_obj));
    }

    let mut path_obj = original_path.as_object().cloned().unwrap_or_default();
    path_obj.insert("coordinates".into(), Value::Array(coordinates));
    path_obj.insert("pointTypes".into(), Value::Array(point_types));
    path_obj.insert("contourInfo".into(), Value::Array(contour_info));
    if any_attrs {
        path_obj.insert("pointAttributes".into(), Value::Array(point_attributes));
    } else {
        path_obj.remove("pointAttributes");
    }
    Value::Object(path_obj)
}

/// Encode changed geometry while preserving native per-point and per-contour fields through
/// point identities, and retaining Fontra's packed path representation when originally used.
fn write_path(original_path: &Value, glyph: &norad::Glyph) -> Value {
    if is_packed_path(original_path) {
        return write_packed_path(original_path, glyph);
    }
    let orig_contours = original_path
        .get("contours")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let contours: Vec<Value> = glyph
        .contours
        .iter()
        .map(|contour| {
            let points = &contour.points;
            let closed = points
                .first()
                .is_some_and(|point| point.typ != norad::PointType::Move);
            let source_contour = points.iter().find_map(|point| {
                parse_fontra_point_id(point.identifier()?.as_str()).map(|(c, _)| c)
            });
            let encoded_points: Vec<Value> = points
                .iter()
                .enumerate()
                .map(|(index, point)| {
                    let previous = point
                        .identifier()
                        .and_then(|id| parse_fontra_point_id(id.as_str()))
                        .and_then(|(ci, pi)| {
                            orig_contours
                                .get(ci)?
                                .get("points")?
                                .as_array()?
                                .get(pi)
                                .and_then(Value::as_object)
                        });
                    let mut out = previous.cloned().unwrap_or_default();
                    for (key, value) in [("x", point.x), ("y", point.y)] {
                        if previous.is_none()
                            || !close(
                                out.get(key).and_then(Value::as_f64).unwrap_or_default(),
                                value,
                            )
                        {
                            out.insert(key.into(), number(value));
                        }
                    }
                    out.remove("type");
                    out.remove("smooth");
                    if point.typ == norad::PointType::OffCurve {
                        let kind = match off_curve_kind(points, closed, index) {
                            Kind::Quad => "quad",
                            Kind::Cubic | Kind::On => "cubic",
                        };
                        out.insert("type".into(), kind.into());
                    } else if point.smooth {
                        out.insert("smooth".into(), true.into());
                    }
                    Value::Object(out)
                })
                .collect();
            let mut contour_obj = source_contour
                .and_then(|ci| orig_contours.get(ci))
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            contour_obj.insert("points".into(), Value::Array(encoded_points));
            contour_obj.insert("isClosed".into(), closed.into());
            Value::Object(contour_obj)
        })
        .collect();
    let mut path_obj = original_path.as_object().cloned().unwrap_or_default();
    path_obj.insert("contours".into(), Value::Array(contours));
    Value::Object(path_obj)
}

/// Keep native fields on anchors matched by name, consuming each original at most once.
fn write_anchors(original: &Value, glyph: &norad::Glyph) -> Value {
    let mut originals = original
        .as_array()
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    glyph
        .anchors
        .iter()
        .map(|anchor| {
            let name = anchor.name.as_ref().map(norad::Name::as_str);
            let previous = originals
                .iter()
                .position(|item| item["name"].as_str() == name)
                .map(|index| originals.remove(index));
            let mut record = previous
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            if let Some(name) = name {
                record.insert("name".into(), name.into());
            }
            for (key, value) in [("x", anchor.x), ("y", anchor.y)] {
                if previous.is_none()
                    || !close(
                        record.get(key).and_then(Value::as_f64).unwrap_or_default(),
                        value,
                    )
                {
                    record.insert(key.into(), number(value));
                }
            }
            Value::Object(record)
        })
        .collect()
}

/// Merge a default layer or a source sub-layer into its native static glyph.
fn merge_layer(glyph: &mut Value, layer: &str, name: &str, edited: &norad::Glyph) {
    let current = &glyph["layers"][layer]["glyph"];
    let imported = if current.is_object() {
        read_layer(name, current, &[], &mut Vec::new()).ok()
    } else {
        None
    };
    let imported = imported.as_ref();
    let width_changed = imported.is_none_or(|old| !close(old.width, edited.width));
    let shapes_changed = imported.is_none_or(|old| !same_shapes(old, edited));
    let anchors_changed = imported.is_none_or(|old| !same_anchors(old, edited));
    let components = smart::components(edited);
    let components_changed = current["components"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        != components.as_slice();
    if !width_changed && !shapes_changed && !anchors_changed && !components_changed {
        return;
    }
    if !glyph["layers"].is_object() {
        glyph["layers"] = json!({});
    }
    let layer = &mut glyph["layers"][layer];
    if !layer.is_object() {
        *layer = json!({});
    }
    let target = &mut layer["glyph"];
    if !target.is_object() {
        *target = json!({});
    }
    if width_changed {
        target["xAdvance"] = number(edited.width);
    }
    if shapes_changed {
        target["path"] = write_path(&target["path"], edited);
    }
    if components_changed {
        target["components"] = components.into();
    }
    if anchors_changed {
        target["anchors"] = write_anchors(&target["anchors"], edited);
    }
}

/// One kerning table: groups on each side, the source identifiers, values by pair,
/// and original file row order for minimal-diff write-back.
#[derive(Clone, Default)]
struct KernTable {
    groups1: BTreeMap<String, Vec<String>>,
    groups2: BTreeMap<String, Vec<String>>,
    sources: Vec<String>,
    values: BTreeMap<(String, String), Vec<Option<f64>>>,
    groups1_order: Vec<String>,
    groups2_order: Vec<String>,
    pair_order: Vec<(String, String)>,
}

impl PartialEq for KernTable {
    fn eq(&self, other: &Self) -> bool {
        self.groups1 == other.groups1
            && self.groups2 == other.groups2
            && self.sources == other.sources
            && self.values == other.values
    }
}

/// `kerning.csv`: tables by type, in file order.
fn read_kerning(folder: &Path) -> Result<Vec<(String, KernTable)>, String> {
    let path = folder.join(KERNING);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(b';')
        .has_headers(false)
        .flexible(true)
        .from_path(&path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let rows: Vec<Vec<String>> = reader
        .records()
        .map(|record| {
            record
                .map(|record| record.iter().map(str::to_owned).collect())
                .map_err(|error| format!("{}: {error}", path.display()))
        })
        .collect::<Result<_, _>>()?;
    let blank = |row: &Vec<String>| row.iter().all(String::is_empty);
    let mut tables = Vec::new();
    let mut table: Option<(String, KernTable)> = None;
    let mut section = "";
    let mut index = 0;
    while index < rows.len() {
        let row = &rows[index];
        index += 1;
        if blank(row) {
            section = "";
            continue;
        }
        match row[0].as_str() {
            "TYPE" => {
                tables.extend(table.take());
                let kind = rows
                    .get(index)
                    .and_then(|row| row.first())
                    .cloned()
                    .unwrap_or_default();
                index += 1;
                table = Some((kind, KernTable::default()));
                section = "";
            }
            "GROUPS1" | "GROUPS" => section = "groups1",
            "GROUPS2" => section = "groups2",
            "VALUES" => {
                if let (Some((_, table)), Some(header)) = (table.as_mut(), rows.get(index)) {
                    table.sources = header.iter().skip(2).cloned().collect();
                }
                index += 1;
                section = "values";
            }
            _ => {
                let Some((_, table)) = table.as_mut() else {
                    return Err(format!("{}: kerning before a TYPE row", path.display()));
                };
                match section {
                    "groups1" => {
                        if !table.groups1.contains_key(&row[0]) {
                            table.groups1_order.push(row[0].clone());
                        }
                        table.groups1.insert(row[0].clone(), row[1..].to_vec());
                    }
                    "groups2" => {
                        if !table.groups2.contains_key(&row[0]) {
                            table.groups2_order.push(row[0].clone());
                        }
                        table.groups2.insert(row[0].clone(), row[1..].to_vec());
                    }
                    "values" if row.len() >= 2 => {
                        let key = (row[0].clone(), row[1].clone());
                        if !table.values.contains_key(&key) {
                            table.pair_order.push(key.clone());
                        }
                        let values = row[2..]
                            .iter()
                            .map(|cell| cell.trim().parse::<f64>().ok())
                            .collect();
                        table.values.insert(key, values);
                    }
                    _ => {}
                }
            }
        }
    }
    tables.extend(table);
    Ok(tables)
}

/// Rows as Fontra's `csv.writer(delimiter=";")` writes them; an empty row is a blank line.
fn csv_text(rows: &[Vec<String>], crlf: bool) -> Result<String, String> {
    let terminator = if crlf { "\r\n" } else { "\n" };
    let mut text = String::new();
    for row in rows {
        if row.is_empty() {
            text.push_str(terminator);
            continue;
        }
        let mut writer = csv::WriterBuilder::new()
            .delimiter(b';')
            .flexible(true)
            .terminator(if crlf {
                csv::Terminator::CRLF
            } else {
                csv::Terminator::Any(b'\n')
            })
            .from_writer(Vec::new());
        writer
            .write_record(row)
            .map_err(|error| error.to_string())?;
        let bytes = writer.into_inner().map_err(|error| error.to_string())?;
        text.push_str(&String::from_utf8(bytes).map_err(|error| error.to_string())?);
    }
    Ok(text)
}

/// Whether an existing file ends its lines with CRLF, as Python's csv module does; a new
/// file does too.
fn uses_crlf(path: &Path) -> bool {
    std::fs::read(path).map_or(true, |bytes| bytes.windows(2).any(|pair| pair == b"\r\n"))
}

fn write_kerning(tables: &[(String, KernTable)], crlf: bool) -> Result<String, String> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    for (kind, table) in tables {
        if table.values.is_empty() && table.groups1.is_empty() && table.groups2.is_empty() {
            continue;
        }
        if !rows.is_empty() {
            rows.push(vec![]);
        }
        rows.push(vec!["TYPE".into()]);
        rows.push(vec![kind.clone()]);
        rows.push(vec![]);
        for (label, groups, order) in [
            ("GROUPS1", &table.groups1, &table.groups1_order),
            ("GROUPS2", &table.groups2, &table.groups2_order),
        ] {
            rows.push(vec![label.into()]);
            let mut emitted = std::collections::HashSet::with_capacity(groups.len());
            for name in order {
                if let Some(members) = groups.get(name)
                    && emitted.insert(name.as_str())
                {
                    rows.push(
                        std::iter::once(name.clone())
                            .chain(members.iter().cloned())
                            .collect(),
                    );
                }
            }
            for (name, members) in groups {
                if emitted.insert(name.as_str()) {
                    rows.push(
                        std::iter::once(name.clone())
                            .chain(members.iter().cloned())
                            .collect(),
                    );
                }
            }
            rows.push(vec![]);
        }
        rows.push(vec!["VALUES".into()]);
        rows.push(
            ["side1".to_owned(), "side2".to_owned()]
                .into_iter()
                .chain(table.sources.iter().cloned())
                .collect(),
        );
        let mut emitted_pairs = std::collections::HashSet::with_capacity(table.values.len());
        let push_pair = |rows: &mut Vec<Vec<String>>,
                         (left, right): &(String, String),
                         values: &[Option<f64>]| {
            let cells = values.iter().map(|value| {
                value.map_or_else(String::new, |value| match number(value) {
                    Value::Number(number) => number.to_string(),
                    other => other.to_string(),
                })
            });
            rows.push(
                [left.clone(), right.clone()]
                    .into_iter()
                    .chain(cells)
                    .collect(),
            );
        };
        for pair in &table.pair_order {
            if let Some(values) = table.values.get(pair)
                && emitted_pairs.insert((pair.0.as_str(), pair.1.as_str()))
            {
                push_pair(&mut rows, pair, values);
            }
        }
        for (pair, values) in &table.values {
            if emitted_pairs.insert((pair.0.as_str(), pair.1.as_str())) {
                push_pair(&mut rows, pair, values);
            }
        }
    }
    csv_text(&rows, crlf)
}

/// A kerning side in UFO terms: `@name` is a group on that side.
fn ufo_side(side: &str, first: bool) -> String {
    match side.strip_prefix('@') {
        Some(group) if first => format!("public.kern1.{group}"),
        Some(group) => format!("public.kern2.{group}"),
        None => side.to_owned(),
    }
}

fn fontra_side(side: &str) -> String {
    side.strip_prefix("public.kern1.")
        .or_else(|| side.strip_prefix("public.kern2."))
        .map_or_else(|| side.to_owned(), |group| format!("@{group}"))
}

fn compact(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric() || *c == '-')
        .collect()
}

/// Convert a `.fontra` folder to UFO sources and, when it has axes or several sources, a
/// designspace. Unread data is listed in the result's warnings.
pub fn to_ufo_files(folder: &Path) -> Result<ConversionResult, String> {
    if !std::fs::symlink_metadata(folder)
        .map_err(|e| e.to_string())?
        .is_dir()
    {
        return Err("expected a real Fontra directory".into());
    }
    for name in [FONT_DATA, GLYPH_INFO, FEATURES, KERNING, GLYPHS] {
        let path = folder.join(name);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if (name == GLYPHS && meta.is_dir()) || (name != GLYPHS && meta.is_file()) => {
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            _ => return Err(format!("invalid Fontra input: {}", path.display())),
        }
    }
    let font = FontData::read(folder)?;
    let mut warnings = font.warnings.clone();
    let info = GlyphInfo::read(folder)?;
    let glyph_files = read_glyph_files(folder)?;
    let kerning = read_kerning(folder)?;
    let features = std::fs::read_to_string(folder.join(FEATURES)).unwrap_or_default();
    let font_info = &font.data["fontInfo"];
    let family = font_info["familyName"]
        .as_str()
        .filter(|name| !name.trim().is_empty())
        .map_or_else(
            || {
                folder
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            },
            str::to_owned,
        );
    let family_compact = compact(&family);
    let codepoints: HashMap<&str, &[char]> = info
        .rows
        .iter()
        .map(|(name, codepoints, _)| (name.as_str(), codepoints.as_slice()))
        .collect();
    let mut order: Vec<&str> = info.rows.iter().map(|(name, ..)| name.as_str()).collect();
    for name in glyph_files.keys() {
        if !codepoints.contains_key(name.as_str()) {
            order.push(name);
        }
    }
    let kern = kerning
        .iter()
        .find(|(kind, _)| kind == KERN)
        .map(|(_, table)| table);
    for (kind, _) in kerning.iter().filter(|(kind, _)| kind != KERN) {
        warnings.push(format!("the {kind} kerning table is not read"));
    }

    let temporary = crate::helper_process::TemporaryDirectory::new("runebender-fontra")
        .map_err(|e| e.to_string())?;
    let scratch = temporary.path();
    let result = (|| {
        let mut document = norad::designspace::DesignSpaceDocument {
            format: 5.0,
            ..Default::default()
        };
        for axis in &font.axes {
            document.axes.push(norad::designspace::Axis {
                name: axis.name.clone(),
                tag: axis.tag.clone(),
                minimum: Some(f64::from(narrow(axis.minimum))),
                default: f64::from(narrow(axis.default)),
                maximum: Some(f64::from(narrow(axis.maximum))),
                hidden: axis.hidden,
                map: (!axis.mapping.is_empty()).then(|| {
                    axis.mapping
                        .iter()
                        .map(|&(input, output)| norad::designspace::AxisMapping {
                            input: f64::from(narrow(input)),
                            output: f64::from(narrow(output)),
                        })
                        .collect()
                }),
                ..Default::default()
            });
        }
        let mut used = std::collections::HashSet::new();
        let mut matched_layers = std::collections::HashSet::new();
        for source in &font.sources {
            let mut filename = format!("{family_compact}-{}.ufo", compact(&source.name));
            let mut suffix = 1;
            while !used.insert(filename.clone()) {
                suffix += 1;
                filename = format!("{family_compact}-{}-{suffix}.ufo", compact(&source.name));
            }
            let mut ufo = norad::Font::new();
            fill_font_info(&mut ufo.font_info, &font, source, &family)?;
            ufo.features.clone_from(&features);
            let mut imported = Vec::new();
            for name in &order {
                let Some((_, glyph, _)) = glyph_files.get(*name) else {
                    continue;
                };
                let Some(layer_name) = font.layer_for(glyph, source) else {
                    continue;
                };
                matched_layers.insert((name.to_string(), layer_name.to_owned()));
                let static_glyph = &glyph["layers"][layer_name]["glyph"];
                let codepoints = codepoints.get(name).copied().unwrap_or_default();
                let mut drawing = read_layer(name, static_glyph, codepoints, &mut warnings)?;
                smart::import_axes(glyph, &mut drawing);
                ufo.default_layer_mut().insert_glyph(drawing);
                for (index, local) in glyph["sources"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    if local["inactive"].as_bool().unwrap_or(false) {
                        continue;
                    }
                    let matches = match local["locationBase"].as_str() {
                        Some(id) => {
                            id == source.id
                                && font.axes.iter().all(|axis| {
                                    local["location"][&axis.name]
                                        .as_f64()
                                        .is_none_or(|v| v == source.location[&axis.name])
                                })
                        }
                        None => {
                            same_location(&font.full_location(&local["location"]), &source.location)
                        }
                    };
                    let Some(pole) = matches.then(|| smart::pole(glyph, local)).flatten() else {
                        continue;
                    };
                    let key = local["layerName"]
                        .as_str()
                        .ok_or("Fontra pole has no layer name")?;
                    let mut drawing =
                        read_layer(name, &glyph["layers"][key]["glyph"], &[], &mut warnings)?;
                    pole.write_to_lib(&mut drawing.lib);
                    ufo.layers
                        .get_or_create_layer(&smart::pole_name(index))
                        .map_err(|e| e.to_string())?
                        .insert_glyph(drawing);
                    matched_layers.insert((name.to_string(), key.to_owned()));
                }
                imported.push(*name);
                // The source's sub-layers, `<layer>^<name>`, become UFO layers named `<name>`.
                for (key, sub_layer) in glyph["layers"].as_object().into_iter().flatten() {
                    let Some(sub_name) = sub_layer_name(key, layer_name) else {
                        continue;
                    };
                    let drawing = read_layer(name, &sub_layer["glyph"], &[], &mut warnings)?;
                    let target = match ufo.layers.get_mut(sub_name) {
                        Some(target) => target,
                        None => ufo
                            .layers
                            .new_layer(sub_name)
                            .map_err(|error| format!("layer {sub_name}: {error}"))?,
                    };
                    target.insert_glyph(drawing);
                    matched_layers.insert((name.to_string(), key.clone()));
                }
            }
            super::metadata::lib_keys::write_foreign_glyphs(
                &mut ufo.lib,
                imported,
                order.iter().copied(),
            );
            ufo.lib.insert(
                super::metadata::lib_keys::GLYPH_ORDER_KEY.into(),
                plist::Value::Array(order.iter().map(|&name| name.into()).collect()),
            );
            if let Some(kern) = kern {
                for (group, members) in kern
                    .groups1
                    .iter()
                    .map(|(group, members)| (format!("public.kern1.{group}"), members))
                    .chain(
                        kern.groups2
                            .iter()
                            .map(|(group, members)| (format!("public.kern2.{group}"), members)),
                    )
                {
                    let members = members
                        .iter()
                        .filter(|member| !member.is_empty())
                        .map(|member| norad::Name::new(member))
                        .collect::<Result<_, _>>()
                        .map_err(|error| format!("kerning group {group}: {error}"))?;
                    ufo.groups.insert(
                        norad::Name::new(&group).map_err(|error| error.to_string())?,
                        members,
                    );
                }
                if let Some(column) = kern.sources.iter().position(|id| *id == source.id) {
                    for ((left, right), values) in &kern.values {
                        let Some(Some(value)) = values.get(column) else {
                            continue;
                        };
                        let (left, right) = (ufo_side(left, true), ufo_side(right, false));
                        ufo.kerning
                            .entry(norad::Name::new(&left).map_err(|error| error.to_string())?)
                            .or_default()
                            .insert(
                                norad::Name::new(&right).map_err(|error| error.to_string())?,
                                *value,
                            );
                    }
                }
            }
            ufo.save(scratch.join(&filename))
                .map_err(|error| format!("{filename}: {error}"))?;
            document.sources.push(norad::designspace::Source {
                familyname: Some(family.clone()),
                stylename: Some(source.name.clone()),
                name: Some(source.id.clone()),
                filename,
                location: font
                    .axes
                    .iter()
                    .map(|axis| norad::designspace::Dimension {
                        name: axis.name.clone(),
                        xvalue: Some(f64::from(narrow(source.location[&axis.name]))),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            });
        }
        let skipped = glyph_files
            .iter()
            .flat_map(|(name, (_, glyph, _))| {
                glyph["layers"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(move |(layer, _)| (name.clone(), layer.clone()))
            })
            .filter(|key| !matched_layers.contains(key))
            .count();
        if skipped > 0 {
            warnings.push(format!(
                "{skipped} glyph layers between sources are not read"
            ));
        }
        if !font.axes.is_empty() || document.sources.len() > 1 {
            document
                .save(scratch.join(format!("{family_compact}.designspace")))
                .map_err(|error| error.to_string())?;
        }
        Ok::<_, String>(())
    })();
    let files = result.and_then(|()| collect_text_files(scratch));
    Ok(ConversionResult {
        family_name: family,
        files: files?,
        warnings,
    })
}

fn fill_font_info(
    info: &mut norad::FontInfo,
    font: &FontData,
    source: &FontSource,
    family: &str,
) -> Result<(), String> {
    let text = |key: &str| font.data["fontInfo"][key].as_str().map(str::to_owned);
    info.family_name = Some(family.to_owned());
    info.style_name = Some(source.name.clone());
    info.units_per_em = norad::fontinfo::NonNegativeIntegerOrFloat::new(font.units_per_em);
    info.copyright = text("copyright");
    info.trademark = text("trademark");
    info.open_type_name_designer = text("designer");
    info.open_type_name_designer_url = text("designerURL");
    info.open_type_name_manufacturer = text("manufacturer");
    info.open_type_name_manufacturer_url = text("manufacturerURL");
    info.open_type_name_license = text("licenseDescription");
    info.open_type_name_license_url = text("licenseInfoURL");
    info.open_type_name_description = text("description");
    info.open_type_os2_vendor_id = text("vendorID");
    info.version_major = font.data["fontInfo"]["versionMajor"]
        .as_i64()
        .and_then(|value| i32::try_from(value).ok());
    info.version_minor = font.data["fontInfo"]["versionMinor"]
        .as_u64()
        .and_then(|value| u32::try_from(value).ok());
    let source_data = &font.data["sources"][&source.id];
    let metric = |key: &str| source_data["lineMetricsHorizontalLayout"][key]["value"].as_f64();
    info.ascender = metric("ascender");
    info.descender = metric("descender");
    info.x_height = metric("xHeight");
    info.cap_height = metric("capHeight");
    info.italic_angle = source_data["italicAngle"]
        .as_f64()
        .filter(|angle| *angle != 0.0);
    Ok(())
}

fn collect_text_files(root: &Path) -> Result<Vec<ConvertedFile>, String> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory)
            .map_err(|error| format!("{}: {error}", directory.display()))?
        {
            let path = entry
                .map_err(|error| format!("{}: {error}", directory.display()))?
                .path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            let relative = path
                .strip_prefix(root)
                .map_err(|error| error.to_string())?
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            let text = std::fs::read_to_string(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            files.push(ConvertedFile {
                path: relative,
                text,
            });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

fn copy_folder(from: &Path, to: &Path) -> Result<(), String> {
    if !std::fs::symlink_metadata(from)
        .map_err(|e| e.to_string())?
        .is_dir()
    {
        return Err(format!(
            "expected a real Fontra directory at {}",
            from.display()
        ));
    }
    std::fs::create_dir(to).map_err(|error| format!("{}: {error}", to.display()))?;
    for entry in std::fs::read_dir(from).map_err(|error| format!("{}: {error}", from.display()))? {
        let entry = entry.map_err(|error| format!("{}: {error}", from.display()))?;
        let path = entry.path();
        let target = to.join(entry.file_name());
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        if kind.is_dir() {
            copy_folder(&path, &target)?;
        } else if kind.is_file() {
            std::fs::copy(&path, &target)
                .map_err(|error| format!("{}: {error}", path.display()))?;
        } else {
            return Err(format!(
                "unsupported symlink or special file: {}",
                path.display()
            ));
        }
    }
    Ok(())
}

fn write_text(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    std::fs::write(path, text).map_err(|error| format!("{}: {error}", path.display()))
}

/// Write `original` with the working copy's edits merged in, as a new folder at `stage`.
pub fn write_back(original: &Path, sources: &[WorkingSource], stage: &Path) -> Result<(), String> {
    let imported = sources
        .iter()
        .map(|source| {
            super::metadata::lib_keys::read_foreign_glyphs(&source.font).ok_or(
                "the working copy has no imported glyph inventory; reopen the original source",
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    copy_folder(original, stage)?;
    let mut font = FontData::read(stage)?;
    let font_sources: Vec<(&FontSource, &WorkingSource)> = sources
        .iter()
        .map(|working| {
            let found = match &working.name {
                Some(name) => font.sources.iter().find(|source| source.id == *name),
                None if font.sources.len() == 1 => font.sources.first(),
                None => None,
            };
            found.map(|source| (source, working)).ok_or_else(|| {
                format!(
                    "{} has no source in the Fontra folder; new sources save only as UFO",
                    working.filename
                )
            })
        })
        .collect::<Result<_, _>>()?;

    // Font-wide metadata (`unitsPerEm`, `fontInfo`) from the first source, plus per-source names,
    // line metrics, and italic angles.
    let mut data = font.data.clone();
    if let Some((_, first)) = font_sources.first() {
        let info = &first.font.font_info;
        if let Some(upm) = info.units_per_em.map(|value| value.as_f64())
            && !close(data["unitsPerEm"].as_f64().unwrap_or(1000.0), upm)
        {
            data["unitsPerEm"] = number(upm);
        }
        let text_fields: [(&str, Option<&str>); 10] = [
            ("copyright", info.copyright.as_deref()),
            ("trademark", info.trademark.as_deref()),
            ("designer", info.open_type_name_designer.as_deref()),
            ("designerURL", info.open_type_name_designer_url.as_deref()),
            ("manufacturer", info.open_type_name_manufacturer.as_deref()),
            (
                "manufacturerURL",
                info.open_type_name_manufacturer_url.as_deref(),
            ),
            ("licenseDescription", info.open_type_name_license.as_deref()),
            ("licenseInfoURL", info.open_type_name_license_url.as_deref()),
            ("description", info.open_type_name_description.as_deref()),
            ("vendorID", info.open_type_os2_vendor_id.as_deref()),
        ];
        for (key, value) in text_fields {
            let current = data["fontInfo"][key].as_str();
            if current != value {
                match value {
                    Some(text) => {
                        if !data["fontInfo"].is_object() {
                            data["fontInfo"] = json!({});
                        }
                        data["fontInfo"][key] = Value::String(text.to_owned());
                    }
                    None => {
                        if let Some(obj) = data["fontInfo"].as_object_mut() {
                            obj.remove(key);
                        }
                    }
                }
            }
        }
        for (key, value) in [
            ("versionMajor", info.version_major.map(i64::from)),
            ("versionMinor", info.version_minor.map(i64::from)),
        ] {
            let current = data["fontInfo"][key].as_i64();
            if current != value {
                match value {
                    Some(version) => {
                        if !data["fontInfo"].is_object() {
                            data["fontInfo"] = json!({});
                        }
                        data["fontInfo"][key] = json!(version);
                    }
                    None => {
                        if let Some(obj) = data["fontInfo"].as_object_mut() {
                            obj.remove(key);
                        }
                    }
                }
            }
        }
    }
    for (source, working) in &font_sources {
        if source.id.is_empty() {
            continue;
        }
        let entry = &mut data["sources"][&source.id];
        let info = &working.font.font_info;
        if let Some(style_name) = info
            .style_name
            .as_deref()
            .filter(|name| !name.trim().is_empty())
            && entry["name"].as_str() != Some(style_name)
        {
            entry["name"] = Value::String(style_name.to_owned());
        }
        for (key, value) in [
            ("ascender", info.ascender),
            ("descender", info.descender),
            ("xHeight", info.x_height),
            ("capHeight", info.cap_height),
        ] {
            if let Some(value) = value {
                let metric = &mut entry["lineMetricsHorizontalLayout"][key];
                if metric["value"].as_f64() != Some(value) {
                    metric["value"] = number(value);
                }
            }
        }
        let angle = info.italic_angle.unwrap_or_default();
        if entry["italicAngle"].as_f64().unwrap_or_default() != angle {
            entry["italicAngle"] = number(angle);
        }
    }
    if data != font.data {
        write_text(
            &stage.join(FONT_DATA),
            &json_order::serialize_preserving(&data, font.order.as_ref()),
        )?;
        font.data = data;
    }

    // The glyph set, in the order of the first source, and Unicode values.
    let mut order: Vec<&str> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut codepoints: HashMap<&str, Vec<char>> = HashMap::new();
    for (_, working) in &font_sources {
        let listed: Vec<&str> = working
            .font
            .lib
            .get(super::metadata::lib_keys::GLYPH_ORDER_KEY)
            .and_then(plist::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(plist::Value::as_string)
            .collect();
        let layer = working.font.default_layer();
        for name in listed
            .into_iter()
            .chain(layer.iter().map(|glyph| glyph.name().as_str()))
        {
            if let Some(glyph) = layer.get_glyph(name)
                && seen.insert(glyph.name().as_str())
            {
                order.push(glyph.name().as_str());
                codepoints.insert(glyph.name().as_str(), glyph.codepoints.iter().collect());
            }
        }
    }
    let info = GlyphInfo::read(stage)?;
    // A glyph absent from every imported source was never editable, not deleted.
    for (name, original_codepoints, _) in &info.rows {
        if !seen.contains(name.as_str())
            && imported
                .iter()
                .all(|names| names.get(name.as_str()) == Some(&false))
        {
            order.push(name);
            codepoints.insert(name, original_codepoints.clone());
        }
    }
    let extra: HashMap<&str, &Vec<String>> = info
        .rows
        .iter()
        .map(|(name, _, rest)| (name.as_str(), rest))
        .collect();
    let active_names: std::collections::HashSet<&str> = order.iter().copied().collect();
    let mut names: Vec<&str> = Vec::with_capacity(order.len());
    let mut emitted_names = std::collections::HashSet::with_capacity(order.len());
    for (existing_name, _, _) in &info.rows {
        if active_names.contains(existing_name.as_str())
            && emitted_names.insert(existing_name.as_str())
        {
            names.push(existing_name.as_str());
        }
    }
    let mut added: Vec<&str> = order
        .iter()
        .copied()
        .filter(|name| emitted_names.insert(name))
        .collect();
    added.sort_unstable();
    names.extend(added);
    let mut rows = vec![info.header.clone()];
    for name in names {
        let mut row = vec![
            name.to_owned(),
            codepoints[name]
                .iter()
                .map(|c| format!("U+{:04X}", u32::from(*c)))
                .collect::<Vec<_>>()
                .join(","),
        ];
        row.extend(
            extra
                .get(name)
                .into_iter()
                .flat_map(|rest| rest.iter().cloned()),
        );
        while row.len() > 2 && row.last().is_some_and(String::is_empty) {
            row.pop();
        }
        rows.push(row);
    }
    let glyph_info = csv_text(&rows, uses_crlf(&stage.join(GLYPH_INFO)))?;
    let glyph_info_path = stage.join(GLYPH_INFO);
    if std::fs::read_to_string(&glyph_info_path).ok().as_deref() != Some(glyph_info.as_str()) {
        write_text(&glyph_info_path, &glyph_info)?;
    }

    // Glyph files: replace changed layers, add new glyphs and sources, drop removed glyphs.
    let mut files = read_glyph_files(stage)?;
    for name in &order {
        let (path, mut glyph, glyph_order) = files.remove(*name).unwrap_or_else(|| {
            (
                stage
                    .join(GLYPHS)
                    .join(format!("{}.json", string_to_file_name(name))),
                json!({"name": name, "sources": [], "layers": {}}),
                None,
            )
        });
        let before = glyph.clone();
        let mut changed_axes = None;
        for (source, working) in &font_sources {
            let Some(edited) = working.font.default_layer().get_glyph(name) else {
                continue;
            };
            let layer_name = match font.layer_for(&glyph, source) {
                Some(layer) => layer.to_owned(),
                None => {
                    let mut layer = if source.id.is_empty() {
                        source.name.clone()
                    } else {
                        source.id.clone()
                    };
                    while glyph["layers"].get(&layer).is_some() {
                        layer.push('*');
                    }
                    let mut entry = json!({"name": source.name, "layerName": layer});
                    if source.id.is_empty() {
                        entry["location"] = json!({});
                    } else {
                        entry["location"] = json!({});
                        entry["locationBase"] = source.id.clone().into();
                    }
                    if !glyph["sources"].is_array() {
                        glyph["sources"] = json!([]);
                    }
                    glyph["sources"]
                        .as_array_mut()
                        .expect("sources is an array")
                        .push(entry);
                    layer
                }
            };
            if let Some(axes) = smart::edited_axes(&before["axes"], edited)? {
                if changed_axes.as_ref().is_some_and(|other| other != &axes) {
                    return Err(format!("{name}: sources have conflicting glyph axis edits"));
                }
                changed_axes = Some(axes);
            }
            merge_layer(&mut glyph, &layer_name, name, edited);
        }
        if let Some(axes) = changed_axes {
            glyph["axes"] = axes;
        }
        // The UFO's extra layers go back as the source's sub-layers, `<layer>^<name>`.
        for (source, working) in &font_sources {
            let Some(layer_name) = font.layer_for(&glyph, source).map(str::to_owned) else {
                continue;
            };
            let default_name = working.font.default_layer().name().to_string();
            let mut kept = std::collections::HashSet::new();
            for ufo_layer in working.font.layers.iter() {
                let sub_name = ufo_layer.name().to_string();
                if sub_name == default_name || sub_name.starts_with("com.runebender.proposal.") {
                    continue;
                }
                let Some(edited) = ufo_layer.get_glyph(name) else {
                    continue;
                };
                if let Some((index, native)) = smart::native_pole(&glyph, &sub_name) {
                    let native = native.to_owned();
                    smart::write_pole(&mut glyph, index, edited)?;
                    kept.insert(native.clone());
                    merge_layer(&mut glyph, &native, name, edited);
                    continue;
                }
                let key = format!("{layer_name}^{sub_name}");
                kept.insert(key.clone());
                merge_layer(&mut glyph, &key, name, edited);
            }
            // A sub-layer the UFO no longer has was deleted.
            if let Some(layers) = glyph["layers"].as_object_mut() {
                layers.retain(|key, _| {
                    sub_layer_name(key, &layer_name).is_none() || kept.contains(key)
                });
            }
        }
        if glyph != before {
            write_text(
                &path,
                &json_order::serialize_preserving(&glyph, glyph_order.as_ref()),
            )?;
        }
    }
    for (name, (path, _, _)) in files {
        if !imported
            .iter()
            .all(|names| names.get(name.as_str()) == Some(&false))
        {
            std::fs::remove_file(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        }
    }

    // Kerning: the "kern" table takes the UFO groups, and the UFO values in the columns of the
    // sources Runebender read; columns of other sources stay as they were.
    let mut tables = read_kerning(stage)?;
    let existing = tables.iter().position(|(kind, _)| kind == KERN);
    let original_kern = existing.map(|index| tables[index].1.clone());
    let mut kern = original_kern.clone().unwrap_or_default();
    for (source, _) in &font_sources {
        if !kern.sources.contains(&source.id) {
            kern.sources.push(source.id.clone());
        }
    }
    let width = kern.sources.len();
    for values in kern.values.values_mut() {
        values.resize(width, None);
    }
    kern.groups1.clear();
    kern.groups2.clear();
    if let Some((_, first)) = font_sources.first() {
        for (group, members) in &first.font.groups {
            let members: Vec<String> = members.iter().map(|m| m.as_str().to_owned()).collect();
            if let Some(name) = group.as_str().strip_prefix("public.kern1.") {
                kern.groups1.insert(name.to_owned(), members);
            } else if let Some(name) = group.as_str().strip_prefix("public.kern2.") {
                kern.groups2.insert(name.to_owned(), members);
            }
        }
    }
    for (source, working) in &font_sources {
        let column = kern
            .sources
            .iter()
            .position(|id| *id == source.id)
            .expect("every read source has a column");
        for values in kern.values.values_mut() {
            values[column] = None;
        }
        for (left, pairs) in &working.font.kerning {
            for (right, value) in pairs {
                kern.values
                    .entry((fontra_side(left.as_str()), fontra_side(right.as_str())))
                    .or_insert_with(|| vec![None; width])[column] = Some(*value);
            }
        }
    }
    kern.values
        .retain(|_, values| values.iter().any(Option::is_some));
    let empty = kern.values.is_empty() && kern.groups1.is_empty() && kern.groups2.is_empty();
    let changed = match &original_kern {
        Some(original) => *original != kern,
        None => !empty,
    };
    if changed {
        match existing {
            Some(index) => tables[index].1 = kern,
            None => tables.insert(0, (KERN.into(), kern)),
        }
        let path = stage.join(KERNING);
        write_text(&path, &write_kerning(&tables, uses_crlf(&path))?)?;
    }

    // Feature text from the first source.
    if let Some((_, first)) = font_sources.first() {
        let path = stage.join(FEATURES);
        let current = std::fs::read_to_string(&path).unwrap_or_default();
        if current != first.font.features {
            if first.font.features.is_empty() {
                let _ = std::fs::remove_file(&path);
            } else {
                write_text(&path, &first.font.features)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::foreign::same_drawing;
    use super::*;

    fn fixture(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("rb-fontra-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("Test.fontra");
        write_text(
            &folder.join(FONT_DATA),
            r#"{
"unitsPerEm": 1000,
"fontInfo": {"familyName": "Test Sans"},
"axes": {"axes": [{"name": "Weight", "label": "Weight", "tag": "wght",
"minValue": 100, "defaultValue": 400, "maxValue": 900,
"mapping": [[100, 0], [400, 50], [900, 100]]}]},
"sources": {
"light": {"name": "Light", "location": {"Weight": 0},
"lineMetricsHorizontalLayout": {"ascender": {"value": 750}}},
"regular": {"name": "Regular", "location": {"Weight": 50}},
"bold": {"name": "Bold", "location": {"Weight": 100}}
}
}
"#,
        )
        .unwrap();
        write_text(
            &folder.join(GLYPH_INFO),
            "glyph name;code points\r\nA;U+0041\r\nAacute;U+00C1\r\n",
        )
        .unwrap();
        let layer = |width: i64| {
            json!({"glyph": {
                "path": {"contours": [{"points": [
                    {"x": 0, "y": 0}, {"x": 100, "y": 700},
                    {"x": 150, "y": 720, "type": "cubic"}, {"x": 250, "y": 720, "type": "cubic"},
                    {"x": 300, "y": 700, "smooth": true}
                ], "isClosed": true}]},
                "xAdvance": width,
                "anchors": [{"name": "top", "x": 200, "y": 720}]
            }})
        };
        let mut glyph = json!({"name": "A", "sources": [], "layers": {}});
        for (id, width) in [("light", 500), ("regular", 550), ("bold", 600)] {
            glyph["sources"]
                .as_array_mut()
                .unwrap()
                .push(json!({"name": id, "layerName": id, "location": {}, "locationBase": id}));
            glyph["layers"][id] = layer(width);
        }
        write_text(&folder.join("glyphs/A^1.json"), &fontra_json(&glyph)).unwrap();
        let accented = json!({"name": "Aacute",
        "sources": [{"name": "Regular", "layerName": "default", "location": {"Weight": 50}}],
        "layers": {"default": {"glyph": {"xAdvance": 550, "components": [
            {"name": "A", "transformation": {"translateX": 10, "scaleX": -1}}
        ]}}}});
        write_text(
            &folder.join("glyphs/Aacute^1.json"),
            &fontra_json(&accented),
        )
        .unwrap();
        write_text(
            &folder.join(KERNING),
            "TYPE\r\nkern\r\n\r\nGROUPS1\r\nA;A;Aacute\r\n\r\nGROUPS2\r\n\r\nVALUES\r\nside1;side2;light;regular;bold\r\n@A;A;-10;;-30\r\n",
        )
        .unwrap();
        folder
    }

    fn load(files: &ConversionResult, root: &Path) -> Vec<WorkingSource> {
        for file in &files.files {
            write_text(&root.join(&file.path), &file.text).unwrap();
        }
        super::super::foreign::read_working_copy(&root.join("TestSans.designspace")).unwrap()
    }

    #[test]
    fn skipped_glyphs_keep_their_files_and_rows_after_deletions() {
        let folder = fixture("skipped");
        let mut data = read_json(&folder.join(FONT_DATA)).unwrap();
        data["sources"]["sparse"] =
            json!({"name": "Sparse", "isSparse": true, "location": {"Weight": 75}});
        write_text(&folder.join(FONT_DATA), &fontra_json(&data)).unwrap();
        let mut rows = String::from("glyph name;code points;custom\nA;U+0041\nAacute;U+00C1\n");
        let mut untouched = Vec::new();
        for (name, source) in [
            ("Between", json!({"location": {"Weight": 75}})),
            ("Sparse", json!({"locationBase": "sparse", "location": {}})),
            (
                "Inactive",
                json!({"locationBase": "regular", "inactive": true}),
            ),
        ] {
            let mut source = source;
            source["layerName"] = "original".into();
            let glyph = json!({
                "name": name,
                "axes": [{"name": "local", "minValue": 0, "defaultValue": 0, "maxValue": 1}],
                "customData": {"untouched": [1, 2, 3]},
                "sources": [source],
                "layers": {"original": {"glyph": {"xAdvance": 333, "customData": {"keep": true}}}}
            });
            let path = format!("glyphs/{}.json", string_to_file_name(name));
            // Deliberately unlike the serializer's usual layout.
            let text = format!("  {glyph}\n");
            write_text(&folder.join(&path), &text).unwrap();
            untouched.push((path, text));
            rows.push_str(&format!("{name};U+E001;preserved\n"));
        }
        write_text(&folder.join(GLYPH_INFO), &rows).unwrap();
        let mut sources = load(
            &to_ufo_files(&folder).unwrap(),
            &folder.with_file_name("out"),
        );
        for source in &sources {
            for name in ["Between", "Sparse", "Inactive"] {
                assert!(source.font.get_glyph(name).is_none());
            }
        }
        for source in &mut sources {
            source.font.default_layer_mut().remove_glyph("Aacute");
        }
        sources[1]
            .font
            .default_layer_mut()
            .insert_glyph(norad::Glyph::new("New"));
        let stage = folder.with_file_name("Saved.fontra");
        write_back(&folder, &sources, &stage).unwrap();
        sources[1].font.default_layer_mut().remove_glyph("New");
        let again = folder.with_file_name("Again.fontra");
        write_back(&stage, &sources, &again).unwrap();
        for saved in [&stage, &again] {
            assert!(!saved.join("glyphs/Aacute^1.json").exists());
            for (path, text) in &untouched {
                assert_eq!(std::fs::read_to_string(saved.join(path)).unwrap(), *text);
            }
            let rows = std::fs::read_to_string(saved.join(GLYPH_INFO)).unwrap();
            assert!(!rows.contains("Aacute;"));
            for name in ["Between", "Sparse", "Inactive"] {
                assert!(rows.contains(&format!("{name};U+E001;preserved")));
            }
        }
        assert!(!again.join("glyphs/New^1.json").exists());
        assert!(
            !std::fs::read_to_string(again.join(GLYPH_INFO))
                .unwrap()
                .contains("New;")
        );
        let _ = std::fs::remove_dir_all(folder.parent().unwrap());
    }

    #[test]
    fn width_and_anchor_edits_preserve_other_native_fontra_fields() {
        let folder = fixture("native-layer-fields");
        let path = Path::new("glyphs/A^1.json");
        let mut original = read_json(&folder.join(path)).unwrap();
        let layer = &mut original["layers"]["regular"]["glyph"];
        layer["path"]["customData"] = json!({"layout": "original"});
        layer["path"]["contours"][0]["points"][0]["attrs"] = json!({"identifier": "first-point"});
        layer["anchors"] = json!([
            {"name": "top", "x": 200, "y": 720, "customData": {"identifier": "top"}},
            {"name": "bottom", "y": 5, "customData": {"identifier": "bottom"}}
        ]);
        original["layers"]["regular^Sketch"] = original["layers"]["regular"].clone();
        write_text(&folder.join(path), &fontra_json(&original)).unwrap();
        let mut sources = load(
            &to_ufo_files(&folder).unwrap(),
            &folder.with_file_name("out"),
        );
        let regular = &mut sources[1].font;
        regular
            .default_layer_mut()
            .get_glyph_mut("A")
            .unwrap()
            .width = 615.;
        regular
            .layers
            .get_mut("Sketch")
            .unwrap()
            .get_glyph_mut("A")
            .unwrap()
            .anchors[0]
            .x = 225.;
        let stage = folder.with_file_name("Edited.fontra");
        write_back(&folder, &sources, &stage).unwrap();
        let mut expected = original;
        expected["layers"]["regular"]["glyph"]["xAdvance"] = 615.into();
        expected["layers"]["regular^Sketch"]["glyph"]["anchors"][0]["x"] = 225.into();
        assert_eq!(read_json(&stage.join(path)).unwrap(), expected);
        let _ = std::fs::remove_dir_all(folder.parent().unwrap());
    }

    #[test]
    fn component_payload_follows_identity_through_edits_and_reordering() {
        let folder = fixture("component-payload");
        let path = "glyphs/Aacute^1.json";
        let mut original = read_json(&folder.join(path)).unwrap();
        let components = json!([
            {"name": "A", "location": {"Weight": 75}, "customData": {"owner": "first"},
             "transformation": {"translateX": 10, "scaleX": -1}},
            {"name": "A", "location": {"Weight": 25}, "customData": {"owner": "second"},
             "transformation": {"translateX": 20}},
            {"name": "A", "location": {"Weight": 90}, "customData": {"owner": "deleted"}}
        ]);
        original["layers"]["default"]["glyph"]["components"] = components.clone();
        write_text(&folder.join(path), &fontra_json(&original)).unwrap();
        let mut sources = load(
            &to_ufo_files(&folder).unwrap(),
            &folder.with_file_name("out"),
        );
        let glyph = sources[1]
            .font
            .default_layer_mut()
            .get_glyph_mut("Aacute")
            .unwrap();
        glyph.width += 10.0;
        glyph.components[0].transform.x_offset = 30.0;
        glyph.components.swap(0, 1);
        glyph.components.pop();
        // Same base and same index as the deleted component is not the same identity.
        glyph.components.push(norad::Component::new(
            norad::Name::new("A").unwrap(),
            norad::AffineTransform::default(),
            None,
        ));
        let stage = folder.with_file_name("Saved.fontra");
        write_back(&folder, &sources, &stage).unwrap();
        let saved = read_json(&stage.join(path)).unwrap();
        let output = &saved["layers"]["default"]["glyph"]["components"];
        assert_eq!(output[0], components[1]);
        assert_eq!(output[1]["location"], components[0]["location"]);
        assert_eq!(output[1]["customData"], components[0]["customData"]);
        assert_eq!(output[1]["transformation"]["translateX"], 30);
        assert!(output[2].get("location").is_none());
        assert!(output[2].get("customData").is_none());

        // A second save still uses object-bound data, not the original array positions.
        sources[1]
            .font
            .default_layer_mut()
            .get_glyph_mut("Aacute")
            .unwrap()
            .width += 10.0;
        let again = folder.with_file_name("Again.fontra");
        write_back(&stage, &sources, &again).unwrap();
        assert_eq!(
            read_json(&again.join(path)).unwrap()["layers"]["default"]["glyph"]["components"],
            *output
        );
        let _ = std::fs::remove_dir_all(folder.parent().unwrap());
    }

    #[test]
    fn local_axes_poles_and_component_locations_round_trip_after_editing() {
        use crate::font::model::smart_components::{
            SMART_COMPONENT_AXES_KEY, SMART_COMPONENT_POLE_KEY, SMART_COMPONENT_VALUES_KEY,
        };
        let folder = fixture("smart-glyph");
        let base_path = folder.join("glyphs/A^1.json");
        let mut base = read_json(&base_path).unwrap();
        base["axes"] = json!([{"name":"Width","minValue":-100,"defaultValue":0,"maxValue":100,"customData":{"unit":"test"}}]);
        let wide = base["layers"]["regular"].clone();
        base["layers"]["narrow-part"] = wide.clone();
        base["layers"]["wide-part"] = wide;
        base["sources"].as_array_mut().unwrap().insert(0,json!({"name":"Wide part","locationBase":"regular","location":{"Width":100},"layerName":"wide-part"}));
        base["sources"].as_array_mut().unwrap().insert(1,json!({"name":"Intermediate","locationBase":"regular","location":{"Width":-25},"layerName":"narrow-part"}));
        write_text(&base_path, &fontra_json(&base)).unwrap();
        let user_path = folder.join("glyphs/Aacute^1.json");
        let mut user = read_json(&user_path).unwrap();
        user["layers"]["default"]["glyph"]["components"][0]["location"] = json!({"Width":50});
        user["layers"]["default"]["glyph"]["components"][0]["transformation"] =
            json!({"tCenterX":30,"tCenterY":-18,"skewY":12,"scaleX":1.25});
        write_text(&user_path, &fontra_json(&user)).unwrap();
        let mut sources = load(
            &to_ufo_files(&folder).unwrap(),
            &folder.with_file_name("Working"),
        );
        let font = &mut sources[1].font;
        let axes = font.get_glyph("A").unwrap().lib[SMART_COMPONENT_AXES_KEY]
            .as_array()
            .unwrap();
        assert_eq!(
            axes[0].as_dictionary().unwrap()["name"].as_string(),
            Some("Width")
        );
        let pole = font
            .layers
            .get(&smart::pole_name(0))
            .unwrap()
            .get_glyph("A")
            .unwrap();
        assert_eq!(
            pole.lib[SMART_COMPONENT_POLE_KEY].as_dictionary().unwrap()["Width"]
                .as_signed_integer(),
            Some(2)
        );
        let intermediate = font
            .layers
            .get(&smart::pole_name(1))
            .unwrap()
            .get_glyph("A")
            .unwrap();
        let axis = crate::font::model::smart_components::SmartComponentAxes::from_plist(
            &font.get_glyph("A").unwrap().lib[SMART_COMPONENT_AXES_KEY],
        )
        .unwrap();
        let pole = crate::font::model::smart_components::SmartComponentPole::from_plist(
            &intermediate.lib[SMART_COMPONENT_POLE_KEY],
        )
        .unwrap();
        assert_eq!(pole.coordinate(&axis.axes()[0]), -25.0);
        let edited = font.default_layer_mut().get_glyph_mut("Aacute").unwrap();
        let values = edited
            .lib
            .get_mut(SMART_COMPONENT_VALUES_KEY)
            .unwrap()
            .as_array_mut()
            .unwrap();
        values[0]
            .as_dictionary_mut()
            .unwrap()
            .insert("Width".into(), 75.0.into());
        let stage = folder.with_file_name("Saved.fontra");
        write_back(&folder, &sources, &stage).unwrap();
        assert_eq!(read_json(&stage.join("glyphs/A^1.json")).unwrap(), base);
        user["layers"]["default"]["glyph"]["components"][0]["location"]["Width"] = 75.into();
        assert_eq!(
            read_json(&stage.join("glyphs/Aacute^1.json")).unwrap(),
            user
        );
        let reopened = load(
            &to_ufo_files(&stage).unwrap(),
            &folder.with_file_name("Reopened"),
        );
        let location = reopened[1].font.get_glyph("Aacute").unwrap().lib
            [SMART_COMPONENT_VALUES_KEY]
            .as_array()
            .unwrap();
        assert_eq!(
            location[0].as_dictionary().unwrap()["Width"].as_real(),
            Some(75.0)
        );
        let _ = std::fs::remove_dir_all(folder.parent().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn fontra_rejects_linked_inputs_and_preserved_files() {
        let temp = crate::helper_process::TemporaryDirectory::new("rb-fontra-symlink").unwrap();
        let source = temp.path().join("Example.fontra");
        std::fs::create_dir(&source).unwrap();
        let target = temp.path().join("original");
        std::fs::write(&target, "fixture").unwrap();
        std::os::unix::fs::symlink(&target, source.join(FEATURES)).unwrap();
        assert!(to_ufo_files(&source).is_err());
        assert!(copy_folder(&source, &temp.path().join("saved")).is_err());
        assert_eq!(std::fs::read_to_string(target).unwrap(), "fixture");
    }

    #[test]
    fn file_names_match_fontra() {
        assert_eq!(string_to_file_name("A"), "A^1");
        assert_eq!(string_to_file_name("a"), "a");
        assert_eq!(string_to_file_name("Aacute"), "Aacute^1");
        assert_eq!(string_to_file_name("aaaaaB"), "aaaaaB^01");
        assert_eq!(string_to_file_name(".notdef"), "%2Enotdef");
        assert_eq!(string_to_file_name("con"), "con^0");
        assert_eq!(file_name_to_string("%2Enotdef"), ".notdef");
    }

    #[test]
    fn a_folder_opens_as_ufo_sources_on_a_designspace() {
        let folder = fixture("read");
        let result = to_ufo_files(&folder).unwrap();
        assert!(result.warnings.is_empty(), "{:?}", result.warnings);
        let sources = load(&result, &folder.with_file_name("out"));
        assert_eq!(sources.len(), 3);
        let light = &sources[0].font;
        assert_eq!(light.font_info.ascender, Some(750.0));
        let a = light.get_glyph("A").unwrap();
        assert_eq!(a.width, 500.0);
        let types: Vec<_> = a.contours[0].points.iter().map(|p| p.typ).collect();
        assert_eq!(
            types,
            [
                norad::PointType::Line,
                norad::PointType::Line,
                norad::PointType::OffCurve,
                norad::PointType::OffCurve,
                norad::PointType::Curve
            ]
        );
        assert!(a.contours[0].points[4].smooth);
        assert_eq!(a.codepoints.iter().collect::<Vec<_>>(), ['A']);
        // The component glyph has only a Regular source, found by its location.
        assert!(light.get_glyph("Aacute").is_none());
        let regular = &sources[1].font;
        let component = &regular.get_glyph("Aacute").unwrap().components[0];
        assert_eq!(component.transform.x_scale, -1.0);
        assert_eq!(component.transform.x_offset, 10.0);
        assert_eq!(light.kerning["public.kern1.A"]["A"], -10.0);
        assert!(!regular.kerning.contains_key("public.kern1.A"));
        let _ = std::fs::remove_dir_all(folder.parent().unwrap());
    }

    #[test]
    fn a_source_sub_layer_opens_as_a_ufo_layer_and_saves_back_edited_added_and_deleted() {
        let folder = fixture("sublayers");
        let path = folder.join("glyphs/A^1.json");
        let mut a = read_json(&path).unwrap();
        let mut sketch = a["layers"]["bold"].clone();
        sketch["glyph"]["xAdvance"] = 700.into();
        a["layers"]["bold^Sketch"] = sketch;
        write_text(&path, &fontra_json(&a)).unwrap();

        let result = to_ufo_files(&folder).unwrap();
        assert!(
            !result
                .warnings
                .iter()
                .any(|warning| warning.contains("between sources")),
            "{:?}",
            result.warnings
        );
        let mut sources = load(&result, &folder.with_file_name("out"));
        let bold = &mut sources[2].font;
        assert_eq!(
            bold.layers
                .get("Sketch")
                .unwrap()
                .get_glyph("A")
                .unwrap()
                .width,
            700.0
        );
        assert_eq!(bold.default_layer().get_glyph("A").unwrap().width, 600.0);

        // Edit the sub-layer and add another, as the Layers panel does.
        let mut edited = bold
            .layers
            .get("Sketch")
            .unwrap()
            .get_glyph("A")
            .unwrap()
            .clone();
        edited.width = 720.0;
        bold.layers
            .get_mut("Sketch")
            .unwrap()
            .insert_glyph(edited.clone());
        edited.width = 800.0;
        bold.layers.new_layer("Wide").unwrap().insert_glyph(edited);
        let stage = folder.with_file_name("Saved.fontra");
        write_back(&folder, &sources, &stage).unwrap();
        let saved = read_json(&stage.join("glyphs/A^1.json")).unwrap();
        assert_eq!(saved["layers"]["bold^Sketch"]["glyph"]["xAdvance"], 720);
        assert_eq!(saved["layers"]["bold^Wide"]["glyph"]["xAdvance"], 800);
        assert_eq!(saved["layers"]["bold"]["glyph"]["xAdvance"], 600);

        // Deleting the UFO layer deletes the sub-layer, and only that.
        sources[2].font.layers.remove("Sketch");
        let again = folder.with_file_name("Again.fontra");
        write_back(&stage, &sources, &again).unwrap();
        let saved = read_json(&again.join("glyphs/A^1.json")).unwrap();
        assert!(saved["layers"].get("bold^Sketch").is_none());
        assert_eq!(saved["layers"]["bold^Wide"]["glyph"]["xAdvance"], 800);
        assert_eq!(saved["layers"]["light"]["glyph"]["xAdvance"], 500);
        let _ = std::fs::remove_dir_all(folder.parent().unwrap());
    }

    #[test]
    fn write_back_changes_only_edited_glyphs() {
        let folder = fixture("write");
        let result = to_ufo_files(&folder).unwrap();
        let mut sources = load(&result, &folder.with_file_name("out"));
        let untouched = std::fs::read_to_string(folder.join("glyphs/Aacute^1.json")).unwrap();
        // Widen the bold A, add a glyph, and change a kerning value.
        let bold = &mut sources[2].font;
        bold.default_layer_mut().get_glyph_mut("A").unwrap().width = 640.0;
        let mut b = norad::Glyph::new("B");
        b.width = 300.0;
        b.codepoints = ['B'].into_iter().collect();
        bold.default_layer_mut().insert_glyph(b);
        bold.kerning
            .get_mut("public.kern1.A")
            .unwrap()
            .insert(norad::Name::new("A").unwrap(), -40.0);

        let stage = folder.with_file_name("Saved.fontra");
        write_back(&folder, &sources, &stage).unwrap();

        assert_eq!(
            std::fs::read_to_string(stage.join("glyphs/Aacute^1.json")).unwrap(),
            untouched
        );
        let a = read_json(&stage.join("glyphs/A^1.json")).unwrap();
        assert_eq!(a["layers"]["bold"]["glyph"]["xAdvance"], 640);
        assert_eq!(a["layers"]["light"]["glyph"]["xAdvance"], 500);
        let b = read_json(&stage.join("glyphs/B^1.json")).unwrap();
        assert_eq!(b["sources"][0]["locationBase"], "bold");
        let info = std::fs::read_to_string(stage.join(GLYPH_INFO)).unwrap();
        assert!(info.contains("B;U+0042"), "{info}");
        let kerning = std::fs::read_to_string(stage.join(KERNING)).unwrap();
        assert!(kerning.contains("@A;A;-10;;-40"), "{kerning}");

        // The saved folder reads back with the edits.
        let reread = load(
            &to_ufo_files(&stage).unwrap(),
            &folder.with_file_name("again"),
        );
        assert_eq!(reread[2].font.get_glyph("A").unwrap().width, 640.0);
        assert!(same_drawing(
            reread[0].font.get_glyph("A").unwrap(),
            sources[0].font.get_glyph("A").unwrap()
        ));
        let _ = std::fs::remove_dir_all(folder.parent().unwrap());
    }

    #[test]
    fn json_key_order_is_preserved_for_glyph_and_font_data_edits() {
        let folder = fixture("key-order");
        let original_glyph = concat!(
            "{\n",
            "\"name\": \"A\",\n",
            "\"sources\": [\n",
            "{\n",
            "\"name\": \"Light\",\n",
            "\"locationBase\": \"light\",\n",
            "\"layerName\": \"light\",\n",
            "\"location\": {}\n",
            "},\n",
            "{\n",
            "\"name\": \"Bold\",\n",
            "\"locationBase\": \"bold\",\n",
            "\"layerName\": \"bold\",\n",
            "\"location\": {}\n",
            "}\n",
            "],\n",
            "\"layers\": {\n",
            "\"light\": {\n",
            "\"glyph\": {\n",
            "\"xAdvance\": 500,\n",
            "\"path\": {\n",
            "\"contours\": [\n",
            "{\n",
            "\"points\": [\n",
            "{\"x\": 0, \"y\": 0}\n",
            "],\n",
            "\"isClosed\": true\n",
            "}\n",
            "]\n",
            "},\n",
            "\"customData\": {\n",
            "\"zKey\": 1,\n",
            "\"aKey\": 2\n",
            "}\n",
            "}\n",
            "},\n",
            "\"bold\": {\n",
            "\"glyph\": {\n",
            "\"xAdvance\": 600,\n",
            "\"path\": {\n",
            "\"contours\": []\n",
            "}\n",
            "}\n",
            "}\n",
            "}\n",
            "}\n",
        );
        // Normalize original with Fontra indent=0 formatting while keeping exact non-alphabetical key order.
        let order = json_order::parse_order(original_glyph).unwrap();
        let value: Value = serde_json::from_str(original_glyph).unwrap();
        let canonical_glyph = json_order::serialize_preserving(&value, Some(&order));
        write_text(&folder.join("glyphs/A^1.json"), &canonical_glyph).unwrap();

        let result = to_ufo_files(&folder).unwrap();
        let mut sources = load(&result, &folder.with_file_name("out"));
        sources[0]
            .font
            .default_layer_mut()
            .get_glyph_mut("A")
            .unwrap()
            .width = 515.0;

        let stage = folder.with_file_name("Saved.fontra");
        write_back(&folder, &sources, &stage).unwrap();

        let saved_text = std::fs::read_to_string(stage.join("glyphs/A^1.json")).unwrap();
        let diff_lines = canonical_glyph
            .lines()
            .zip(saved_text.lines())
            .filter(|(a, b)| a != b)
            .collect::<Vec<_>>();
        assert_eq!(
            canonical_glyph.lines().count(),
            saved_text.lines().count(),
            "{saved_text}"
        );
        assert_eq!(
            diff_lines,
            vec![("\"xAdvance\": 500,", "\"xAdvance\": 515,")],
            "width edit should change only the xAdvance line"
        );
        let _ = std::fs::remove_dir_all(folder.parent().unwrap());
    }

    #[test]
    fn point_metadata_survives_outline_edits_and_splits_in_unpacked_and_packed_paths() {
        let folder = fixture("point-meta");
        // Unpacked contours path with per-point attrs and custom contour key in light,
        // and packed path with pointAttributes in bold.
        let glyph = json!({
            "name": "A",
            "sources": [
                {"name": "Light", "locationBase": "light", "layerName": "light", "location": {}},
                {"name": "Bold", "locationBase": "bold", "layerName": "bold", "location": {}}
            ],
            "layers": {
                "light": {
                    "glyph": {
                        "xAdvance": 500,
                        "path": {
                            "contours": [{
                                "points": [
                                    {"x": 0, "y": 0, "attrs": {"corner": "round", "radius": 12}},
                                    {"x": 100, "y": 0, "customTag": "stem"},
                                    {"x": 100, "y": 700},
                                    {"x": 0, "y": 700, "attrs": {"top": true}}
                                ],
                                "isClosed": true,
                                "customContour": "kept"
                            }],
                            "customPath": 9
                        }
                    }
                },
                "bold": {
                    "glyph": {
                        "xAdvance": 600,
                        "path": {
                            "coordinates": [0, 0, 120, 0, 120, 700, 0, 700],
                            "pointTypes": [0, 0, 0, 0],
                            "contourInfo": [{"endPoint": 3, "isClosed": true, "extra": "ok"}],
                            "pointAttributes": [
                                {"corner": "bold"},
                                null,
                                {"peak": 1},
                                null
                            ]
                        }
                    }
                }
            }
        });
        write_text(&folder.join("glyphs/A^1.json"), &fontra_json(&glyph)).unwrap();

        let result = to_ufo_files(&folder).unwrap();
        let mut sources = load(&result, &folder.with_file_name("out"));

        // Move a point and insert a new point into the unpacked light contour (simulating a split).
        let light_a = sources[0]
            .font
            .default_layer_mut()
            .get_glyph_mut("A")
            .unwrap();
        light_a.contours[0].points[0].x = 15.0;
        light_a.contours[0].points.insert(
            2,
            norad::ContourPoint::new(100.0, 350.0, norad::PointType::Line, false, None, None),
        );

        // Move a point and insert a new point into the packed bold contour.
        let bold_a = sources[2]
            .font
            .default_layer_mut()
            .get_glyph_mut("A")
            .unwrap();
        bold_a.contours[0].points[0].x = 20.0;
        bold_a.contours[0].points.insert(
            1,
            norad::ContourPoint::new(60.0, 0.0, norad::PointType::Line, false, None, None),
        );

        let stage = folder.with_file_name("Saved.fontra");
        write_back(&folder, &sources, &stage).unwrap();

        let saved = read_json(&stage.join("glyphs/A^1.json")).unwrap();
        // Unpacked path preserved per-point metadata, custom contour field, and custom path field.
        let light_path = &saved["layers"]["light"]["glyph"]["path"];
        assert_eq!(light_path["customPath"], 9);
        assert_eq!(light_path["contours"][0]["customContour"], "kept");
        let pts = light_path["contours"][0]["points"].as_array().unwrap();
        assert_eq!(pts.len(), 5);
        assert_eq!(pts[0]["x"], 15);
        assert_eq!(pts[0]["attrs"], json!({"corner": "round", "radius": 12}));
        assert_eq!(pts[1]["customTag"], "stem");
        assert!(pts[2].get("attrs").is_none());
        assert_eq!(pts[4]["attrs"], json!({"top": true}));

        // Packed path stayed packed and preserved pointAttributes on surviving points.
        let bold_path = &saved["layers"]["bold"]["glyph"]["path"];
        assert!(bold_path.get("contours").is_none());
        assert_eq!(bold_path["coordinates"][0], 20);
        assert_eq!(bold_path["contourInfo"][0]["endPoint"], 4);
        assert_eq!(bold_path["contourInfo"][0]["extra"], "ok");
        assert_eq!(
            bold_path["pointAttributes"],
            json!([{"corner": "bold"}, null, null, {"peak": 1}, null])
        );
        let _ = std::fs::remove_dir_all(folder.parent().unwrap());
    }

    #[test]
    fn font_info_units_per_em_and_source_names_round_trip_in_font_data() {
        let folder = fixture("font-data-rt");
        let result = to_ufo_files(&folder).unwrap();
        let mut sources = load(&result, &folder.with_file_name("out"));

        sources[0].font.font_info.units_per_em =
            norad::fontinfo::NonNegativeIntegerOrFloat::new(2000.0);
        sources[0].font.font_info.copyright = Some("Copyright 2026 Runebender".into());
        sources[0].font.font_info.open_type_name_designer = Some("Type Designer".into());
        sources[0].font.font_info.open_type_os2_vendor_id = Some("GOOG".into());
        sources[0].font.font_info.version_major = Some(2);
        sources[0].font.font_info.version_minor = Some(5);
        sources[2].font.font_info.style_name = Some("ExtraBold".into());

        let stage = folder.with_file_name("Saved.fontra");
        write_back(&folder, &sources, &stage).unwrap();

        let saved = read_json(&stage.join(FONT_DATA)).unwrap();
        assert_eq!(saved["unitsPerEm"], 2000);
        assert_eq!(saved["fontInfo"]["copyright"], "Copyright 2026 Runebender");
        assert_eq!(saved["fontInfo"]["designer"], "Type Designer");
        assert_eq!(saved["fontInfo"]["vendorID"], "GOOG");
        assert_eq!(saved["fontInfo"]["versionMajor"], 2);
        assert_eq!(saved["fontInfo"]["versionMinor"], 5);
        assert_eq!(saved["sources"]["bold"]["name"], "ExtraBold");

        let reread = load(
            &to_ufo_files(&stage).unwrap(),
            &folder.with_file_name("again"),
        );
        assert_eq!(
            reread[0].font.font_info.copyright.as_deref(),
            Some("Copyright 2026 Runebender")
        );
        assert_eq!(
            reread[2].font.font_info.style_name.as_deref(),
            Some("ExtraBold")
        );
        let _ = std::fs::remove_dir_all(folder.parent().unwrap());
    }

    #[test]
    fn kerning_and_glyph_info_preserve_original_row_order_on_edits() {
        let folder = fixture("csv-order");
        // Write non-alphabetical glyph-info.csv and kerning.csv.
        let orig_info = "glyph name;code points\nAacute;U+00C1\nA;U+0041\n";
        write_text(&folder.join(GLYPH_INFO), orig_info).unwrap();
        let orig_kern = concat!(
            "TYPE\n",
            "kern\n",
            "\n",
            "GROUPS1\n",
            "Z;Aacute\n",
            "A;A\n",
            "\n",
            "GROUPS2\n",
            "\n",
            "VALUES\n",
            "side1;side2;light;regular;bold\n",
            "@Z;A;-15;;-25\n",
            "@A;A;-10;;-30\n",
        );
        write_text(&folder.join(KERNING), orig_kern).unwrap();

        let result = to_ufo_files(&folder).unwrap();
        let mut sources = load(&result, &folder.with_file_name("out"));
        // Edit just one kerning value and add one new glyph.
        sources[2]
            .font
            .kerning
            .get_mut("public.kern1.A")
            .unwrap()
            .insert(norad::Name::new("A").unwrap(), -35.0);
        let mut b = norad::Glyph::new("B");
        b.codepoints = ['B'].into_iter().collect();
        sources[0].font.default_layer_mut().insert_glyph(b);

        let stage = folder.with_file_name("Saved.fontra");
        write_back(&folder, &sources, &stage).unwrap();

        let saved_info = std::fs::read_to_string(stage.join(GLYPH_INFO)).unwrap();
        assert_eq!(
            saved_info,
            "glyph name;code points\nAacute;U+00C1\nA;U+0041\nB;U+0042\n"
        );
        let saved_kern = std::fs::read_to_string(stage.join(KERNING)).unwrap();
        assert_eq!(saved_kern, orig_kern.replace("-30", "-35"));
        let _ = std::fs::remove_dir_all(folder.parent().unwrap());
    }
}
