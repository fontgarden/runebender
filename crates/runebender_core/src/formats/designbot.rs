// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Data-only Designbot scenes and bounded rendering through its installed CLI.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::font::LayerView;
use crate::font::canonical_metadata::CanonicalFontMetadata;
use crate::font::experiments::Experiment;
use crate::font::project::Project;
use crate::font::variable::{GlyphLayerAddress, LayerId, SourceId};
use crate::helper_process::{self, ProcessTree, TemporaryDirectory};

/// Build an isolated-glyph scene directly from one canonical Project source.
pub fn scene_project(
    project: &Project,
    source: SourceId,
    layer: Option<&str>,
    names: &[String],
) -> Result<Value, String> {
    let default = project
        .document_source(source)
        .ok_or("unknown source")?
        .default_layer();
    let selected = layer.map(|name| LayerId {
        source,
        name: name.to_owned(),
    });
    if let Some(selected) = &selected
        && !project
            .document_source_layer_names(source)
            .is_some_and(|names| names.contains(&selected.name.as_str()))
    {
        return Err(format!("no layer named {}", selected.name));
    }
    let units_per_em = project
        .document_font_info(source)
        .ok_or("unknown source font information")?
        .metrics
        .resolved()
        .units_per_em;
    scene_canonical(units_per_em, names, |name| {
        let layer = selected
            .as_ref()
            .filter(|layer| project.document_layer(name, layer).is_some())
            .unwrap_or(&default);
        project
            .document_layer_path(&GlyphLayerAddress {
                glyph: name.to_owned(),
                layer: layer.clone(),
            })
            .map_err(|error| error.to_string())
    })
}

/// Build an isolated-glyph scene from one canonical experiment snapshot.
pub fn scene_experiment(
    project: &Project,
    experiment: &Experiment,
    layer: Option<&str>,
    names: &[String],
) -> Result<Value, String> {
    if let Some(layer) = layer
        && !experiment
            .layer_drafts()
            .any(|(address, _)| address.layer.name == layer)
    {
        return Err(format!("no layer named {layer}"));
    }
    let units_per_em = project
        .document_font_info(experiment.root)
        .ok_or("unknown experiment source font information")?
        .metrics
        .resolved()
        .units_per_em;
    scene_canonical(units_per_em, names, |name| {
        let (selected, _) = experiment
            .selected_layer(name, layer)
            .or_else(|| experiment.selected_layer(name, None))
            .ok_or_else(|| format!("no glyph named {name}"))?;
        experiment
            .layer_path(name, &selected)
            .map_err(|error| error.to_string())
    })
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Scene dimensions are bounded positive integers"
)]
fn scene_canonical(
    units_per_em: f64,
    names: &[String],
    mut path: impl FnMut(&str) -> Result<kurbo::BezPath, String>,
) -> Result<Value, String> {
    use kurbo::Affine;
    if names.is_empty() || names.len() > 256 {
        return Err("proof requires 1 to 256 glyphs".into());
    }
    let columns = names.len().min(6);
    let rows = names.len().div_ceil(columns);
    let cell = 256.0;
    let height = (rows as f64 * cell).min(2048.0);
    let reduction = height / (rows as f64 * cell);
    let scale = 190.0 / units_per_em * reduction;
    let mut paths = Vec::new();
    let mut labels = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let x = ((index % columns) as f64 * cell + 24.0) * reduction;
        let y = height - ((index / columns) as f64 * cell + 205.0) * reduction;
        let path = Affine::translate((x, y)) * Affine::scale(scale) * path(name)?;
        paths.push(json!({"d":path.to_svg()}));
        labels
            .push(json!({"text":name,"x":x,"y":y-24.0*reduction,"size":(12.0*reduction).max(1.0)}));
    }
    Ok(
        json!({"version":1,"width":(columns as f64*cell*reduction).round() as u64,"height":height.round() as u64,"paths":paths,"labels":labels}),
    )
}

/// Measured identity of the invoked Designbot entrypoint.
///
/// The file hash is checked before and after rendering. A wrapper's transitive tools are not
/// attested; this records the resolved path actually passed to the operating system.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RendererIdentity {
    /// Resolved absolute path passed to process spawn; it may itself be a symlink.
    pub executable_path: String,
    /// SHA-256 of that file, measured before and after the invocation.
    pub executable_sha256: String,
    /// Exact command arguments used for this artifact.
    pub command: String,
}

/// Rendered bytes and the measured identity of the invoked entrypoint.
#[derive(Debug)]
pub struct RenderedScene {
    /// PNG or PDF bytes.
    pub bytes: Vec<u8>,
    /// Entrypoint file identity for this invocation.
    pub renderer: RendererIdentity,
}

/// Render a version-1 scene as raw PNG or PDF, preserving the older bytes-only API.
/// Runs off the UI thread.
pub fn render(scene: &Value, pdf: bool) -> Result<Vec<u8>, String> {
    Ok(render_with_identity(scene, pdf)?.bytes)
}

/// Render and return the measured executable identity with the output.
///
/// Uses `DESIGNBOT_BIN` or `designbot` on PATH. Times out after 30 seconds;
/// temporary inputs and output are removed on success or failure.
pub fn render_with_identity(scene: &Value, pdf: bool) -> Result<RenderedScene, String> {
    use std::borrow::Cow;
    use std::io::{Read as _, Write as _};
    use std::{
        fs,
        process::Stdio,
        time::{Duration, Instant},
    };
    let underlays = scene
        .get("underlays")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty());
    let designbot_scene: Cow<'_, Value> = if underlays.is_some() {
        let mut clean = scene.clone();
        if let Some(object) = clean.as_object_mut() {
            object.remove("underlays");
        }
        Cow::Owned(clean)
    } else {
        Cow::Borrowed(scene)
    };
    let temporary = TemporaryDirectory::new("runebender-render").map_err(|e| e.to_string())?;
    let input = temporary.path().join("scene.json");
    let output = temporary
        .path()
        .join(if pdf { "proof.pdf" } else { "proof.png" });
    let errors = temporary.path().join("errors.txt");
    let data = serde_json::to_vec(designbot_scene.as_ref()).map_err(|e| e.to_string())?;
    if data.len() > 8 * 1024 * 1024 {
        return Err("scene exceeds 8 MiB".into());
    }
    fs::File::create(&input)
        .and_then(|mut f| f.write_all(&data))
        .map_err(|e| e.to_string())?;
    let executable = resolve_executable()?;
    let executable_sha256 = hash_executable(&executable)?;
    let mut command = helper_process::command(&executable, &[]);
    command
        .args(["render-scene", if pdf { "--pdf" } else { "--png" }])
        .arg(&output)
        .stdin(fs::File::open(input).map_err(|e| e.to_string())?)
        .stdout(Stdio::null())
        .stderr(fs::File::create(&errors).map_err(|e| e.to_string())?);
    let mut child = ProcessTree::spawn(&mut command).map_err(|e| {
        format!("Designbot unavailable: {e}; install a version supporting render-scene")
    })?;
    let start = Instant::now();
    loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) => {
                if !status.success() {
                    let mut message = String::new();
                    let _ =
                        fs::File::open(errors).map(|f| f.take(4096).read_to_string(&mut message));
                    return Err(format!("Designbot failed: {message}"));
                }
                break;
            }
            None if start.elapsed() > Duration::from_secs(30) => {
                child.stop().map_err(|error| error.to_string())?;
                return Err("Designbot rendering timed out".into());
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    let file = fs::File::open(output).map_err(|error| error.to_string())?;
    let mut bytes = helper_process::read_output(file, 32 * 1024 * 1024, "proof exceeds 32 MiB")?;
    if hash_executable(&executable)? != executable_sha256 {
        return Err("Designbot executable changed during rendering".into());
    }
    if !pdf && let Some(underlays) = underlays {
        bytes = composite_grayscale_underlays(&bytes, scene, underlays)?;
    }
    Ok(RenderedScene {
        bytes,
        renderer: RendererIdentity {
            executable_path: executable.to_string_lossy().into_owned(),
            executable_sha256,
            command: if pdf {
                "render-scene --pdf"
            } else {
                "render-scene --png"
            }
            .into(),
        },
    })
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped non-negative pixel coordinates and 8-bit channels"
)]
fn composite_grayscale_underlays(
    png_bytes: &[u8],
    scene: &Value,
    underlays: &[Value],
) -> Result<Vec<u8>, String> {
    use base64::Engine as _;

    const MAX_UNDERLAY_BYTES: usize = 16 * 1024 * 1024;
    const MAX_UNDERLAY_DIMENSION: u32 = 16_384;
    const MAX_UNDERLAY_PIXELS: u64 = 64_000_000;
    let mut canvas = image::load_from_memory(png_bytes)
        .map_err(|error| format!("decode Designbot PNG: {error}"))?
        .to_rgba8();
    let (out_w, out_h) = canvas.dimensions();
    if out_w == 0 || out_h == 0 {
        return Ok(png_bytes.to_vec());
    }
    let scene_w = scene
        .get("width")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(f64::from(out_w));
    let scene_h = scene
        .get("height")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(f64::from(out_h));
    let px_to_scene_x = scene_w / f64::from(out_w);
    let px_to_scene_y = scene_h / f64::from(out_h);
    let scene_to_px_x = f64::from(out_w) / scene_w;
    let scene_to_px_y = f64::from(out_h) / scene_h;

    for underlay in underlays {
        let Some(cell) = underlay.get("cell").and_then(Value::as_array) else {
            continue;
        };
        if cell.len() != 4 {
            continue;
        }
        let Some(cx0) = cell[0].as_f64() else {
            continue;
        };
        let Some(cy0) = cell[1].as_f64() else {
            continue;
        };
        let Some(cx1) = cell[2].as_f64() else {
            continue;
        };
        let Some(cy1) = cell[3].as_f64() else {
            continue;
        };
        let Some(coeffs) = underlay.get("image_to_scene").and_then(Value::as_array) else {
            continue;
        };
        if coeffs.len() != 6 {
            continue;
        }
        let mut matrix = [0.0; 6];
        let mut valid_matrix = true;
        for (slot, value) in matrix.iter_mut().zip(coeffs) {
            let Some(number) = value.as_f64().filter(|n| n.is_finite()) else {
                valid_matrix = false;
                break;
            };
            *slot = number;
        }
        if !valid_matrix {
            continue;
        }
        let image_to_scene = kurbo::Affine::new(matrix);
        if image_to_scene.determinant().abs() <= 1e-12 {
            continue;
        }
        let scene_to_image = image_to_scene.inverse();
        let Some(encoded) = underlay.get("bytes_base64").and_then(Value::as_str) else {
            continue;
        };
        if encoded.len() > (MAX_UNDERLAY_BYTES / 3 + 2) * 4 {
            return Err("underlay image exceeds 16 MiB".into());
        }
        let raw = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|error| format!("decode underlay base64: {error}"))?;
        if raw.len() > MAX_UNDERLAY_BYTES {
            return Err("underlay image exceeds 16 MiB".into());
        }
        let (src_w, src_h) = image::ImageReader::new(std::io::Cursor::new(&raw))
            .with_guessed_format()
            .map_err(|error| format!("probe underlay image format: {error}"))?
            .into_dimensions()
            .map_err(|error| format!("read underlay image dimensions: {error}"))?;
        if src_w == 0 || src_h == 0 {
            continue;
        }
        if src_w > MAX_UNDERLAY_DIMENSION
            || src_h > MAX_UNDERLAY_DIMENSION
            || u64::from(src_w) * u64::from(src_h) > MAX_UNDERLAY_PIXELS
        {
            return Err(format!(
                "underlay image dimensions {src_w}x{src_h} exceed safety limit"
            ));
        }
        let source = image::load_from_memory(&raw)
            .map_err(|error| format!("decode underlay image: {error}"))?
            .to_rgba8();
        let src_w_f = f64::from(src_w);
        let src_h_f = f64::from(src_h);

        let px_min = (cx0.min(cx1) * scene_to_px_x)
            .floor()
            .clamp(0.0, f64::from(out_w)) as u32;
        let px_max = (cx0.max(cx1) * scene_to_px_x)
            .ceil()
            .clamp(0.0, f64::from(out_w)) as u32;
        let py_min = ((scene_h - cy0.max(cy1)) * scene_to_px_y)
            .floor()
            .clamp(0.0, f64::from(out_h)) as u32;
        let py_max = ((scene_h - cy0.min(cy1)) * scene_to_px_y)
            .ceil()
            .clamp(0.0, f64::from(out_h)) as u32;

        for py in py_min..py_max {
            let sy = scene_h - (f64::from(py) + 0.5) * px_to_scene_y;
            if sy < cy0.min(cy1) || sy > cy0.max(cy1) {
                continue;
            }
            for px in px_min..px_max {
                let sx = (f64::from(px) + 0.5) * px_to_scene_x;
                if sx < cx0.min(cx1) || sx > cx0.max(cx1) {
                    continue;
                }
                let ufo_pt = scene_to_image * kurbo::Point::new(sx, sy);
                let u = ufo_pt.x;
                let v = src_h_f - ufo_pt.y;
                if u < 0.0 || u >= src_w_f || v < 0.0 || v >= src_h_f {
                    continue;
                }
                let sample_luma = sample_bilinear_luma(&source, u, v);
                let pixel = canvas.get_pixel_mut(px, py);
                let [dr, dg, db, da] = pixel.0;
                let max_c = dr.max(dg).max(db);
                let min_c = dr.min(dg).min(db);
                let chroma = max_c - min_c;
                let neutral = (1.0 - f64::from(chroma) / 32.0).clamp(0.0, 1.0);
                let scan_t = (sample_luma / 255.0).clamp(0.0, 1.0);
                let target_factor = (150.0 + scan_t * 105.0) / 255.0;
                let factor = 1.0 - neutral * (1.0 - target_factor);
                pixel.0 = [
                    (f64::from(dr) * factor).round().clamp(0.0, 255.0) as u8,
                    (f64::from(dg) * factor).round().clamp(0.0, 255.0) as u8,
                    (f64::from(db) * factor).round().clamp(0.0, 255.0) as u8,
                    da,
                ];
            }
        }
    }

    let mut out = Vec::new();
    canvas
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|error| format!("encode composited PNG: {error}"))?;
    Ok(out)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped non-negative raster coordinates"
)]
fn sample_bilinear_luma(img: &image::RgbaImage, u: f64, v: f64) -> f64 {
    let (w, h) = img.dimensions();
    let fx = (u - 0.5).clamp(0.0, f64::from(w - 1));
    let fy = (v - 0.5).clamp(0.0, f64::from(h - 1));
    let x0 = fx.floor() as u32;
    let y0 = fy.floor() as u32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let tx = fx - f64::from(x0);
    let ty = fy - f64::from(y0);
    let luma = |x: u32, y: u32| {
        let [r, g, b, a] = img.get_pixel(x, y).0;
        let gray = 0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b);
        let alpha = f64::from(a) / 255.0;
        255.0 * (1.0 - alpha) + gray * alpha
    };
    let top = luma(x0, y0) * (1.0 - tx) + luma(x1, y0) * tx;
    let bottom = luma(x0, y1) * (1.0 - tx) + luma(x1, y1) * tx;
    top * (1.0 - ty) + bottom * ty
}

fn resolve_executable() -> Result<std::path::PathBuf, String> {
    resolve_tool("DESIGNBOT_BIN", "designbot", "Designbot")
}

/// Resolve a renderer executable: the path in `variable` when set, else `name` on `PATH`.
/// `label` names the tool in errors.
pub(crate) fn resolve_tool(
    variable: &str,
    name: &str,
    label: &str,
) -> Result<std::path::PathBuf, String> {
    let requested = std::env::var_os(variable)
        .unwrap_or_else(|| format!("{name}{}", std::env::consts::EXE_SUFFIX).into());
    let requested_path = std::path::PathBuf::from(&requested);
    let candidate = if requested_path.is_absolute() || requested_path.components().count() > 1 {
        requested_path
    } else {
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|directory| directory.join(&requested))
            .find(|path| is_executable_file(path))
            .ok_or_else(|| format!("{label} unavailable: {name} not found on PATH"))?
    };
    if candidate.is_absolute() {
        Ok(candidate)
    } else {
        Ok(std::env::current_dir()
            .map_err(|error| format!("{label} unavailable: {error}"))?
            .join(candidate))
    }
}

fn is_executable_file(path: &std::path::Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

pub(crate) fn hash_executable(path: &std::path::Path) -> Result<String, String> {
    use std::io::Read as _;

    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut digest = Sha256::new();
    let mut chunk = [0_u8; 8 * 1024];
    loop {
        let count = file.read(&mut chunk).map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        digest.update(&chunk[..count]);
    }
    Ok(format!("sha256:{:x}", digest.finalize()))
}

/// Build a one-page specimen from one canonical Project source.
pub fn specimen_project(project: &Project, source: SourceId, text: &str) -> Result<Value, String> {
    let default = project
        .document_source(source)
        .ok_or("unknown source")?
        .default_layer();
    let info = project
        .document_font_info(source)
        .ok_or("unknown source font information")?;
    let layers = project
        .glyph_names()
        .filter_map(|name| {
            project
                .document_layer(name, &default)
                .map(|layer| (name.to_owned(), layer))
        })
        .collect();
    specimen_canonical(
        info.metrics.resolved().units_per_em,
        project.document_feature_text(source).unwrap_or_default(),
        layers,
        project
            .document_font_metadata(source)
            .ok_or("unknown source metadata")?,
        |name| {
            project
                .document_layer_path(&GlyphLayerAddress {
                    glyph: name.to_owned(),
                    layer: default.clone(),
                })
                .map_err(|error| error.to_string())
        },
        text,
    )
}

/// Build a one-page specimen from one canonical experiment snapshot.
pub fn specimen_experiment(
    project: &Project,
    experiment: &Experiment,
    text: &str,
) -> Result<Value, String> {
    let info = project
        .document_font_info(experiment.root)
        .ok_or("unknown experiment source font information")?;
    let names = experiment
        .layer_drafts()
        .map(|(address, _)| address.glyph.clone())
        .collect::<std::collections::BTreeSet<_>>();
    let layers = names
        .into_iter()
        .filter_map(|name| {
            experiment
                .selected_layer(&name, None)
                .map(|(_, layer)| (name, layer))
        })
        .collect();
    specimen_canonical(
        info.metrics.resolved().units_per_em,
        project
            .document_feature_text(experiment.root)
            .unwrap_or_default(),
        layers,
        experiment.font_metadata(),
        |name| {
            let (selected, _) = experiment
                .selected_layer(name, None)
                .ok_or_else(|| format!("missing glyph {name}"))?;
            experiment
                .layer_path(name, &selected)
                .map_err(|error| error.to_string())
        },
        text,
    )
}

fn specimen_canonical<'a>(
    units_per_em: f64,
    features: &str,
    layers: Vec<(String, LayerView<'a>)>,
    metadata: &CanonicalFontMetadata,
    mut path: impl FnMut(&str) -> Result<kurbo::BezPath, String>,
    text: &str,
) -> Result<Value, String> {
    use crate::text::shape::{ShapingFont, ShapingGlyph, ShapingSource};
    use kurbo::Affine;
    if text.is_empty()
        || text.len() > 256
        || !text.is_ascii()
        || text
            .chars()
            .any(|character| character.is_control() && character != '\n')
    {
        return Err(
            "MVP text proofs accept 1 to 256 basic Latin characters, with optional newlines".into(),
        );
    }
    let available = layers
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<std::collections::HashSet<_>>();
    let mut glyphs = layers
        .iter()
        .map(|(name, layer)| ShapingGlyph {
            name: name.clone(),
            advance: layer.width(),
            height: layer.height(),
            unicodes: layer.codepoints().map(u32::from).collect(),
        })
        .collect::<Vec<_>>();
    glyphs.sort_by_key(|glyph| (glyph.name != ".notdef", glyph.name.clone()));
    if glyphs.first().is_none_or(|glyph| glyph.name != ".notdef") {
        glyphs.insert(
            0,
            ShapingGlyph {
                name: ".notdef".into(),
                advance: units_per_em * 0.5,
                height: 0.0,
                unicodes: vec![],
            },
        );
    }
    let shaper = ShapingFont::build(&ShapingSource {
        units_per_em,
        glyphs,
        features: features.to_owned(),
    })?;
    let mut paths = Vec::new();
    let mut labels = Vec::new();
    let mut baseline = 742.0;
    for size in [18.0, 24.0, 36.0, 48.0] {
        let scale = size / units_per_em;
        labels.push(json!({"text":format!("{size} pt / live UFO kerning"),"x":30,"y":baseline+16.0,"size":10}));
        for line in text.lines() {
            let shaped = shaper.shape_with_features(line, false, &[("kern".into(), false)])?;
            let mut x = 30.0;
            let mut previous: Option<&str> = None;
            for item in shaped {
                let name = shaper
                    .glyph_name(item.glyph_id)
                    .ok_or("invalid shaped glyph")?;
                if name == ".notdef" || !available.contains(name) {
                    return Err("specimen contains an unmapped character".into());
                }
                let kern = previous
                    .and_then(|left| metadata.resolved_kerning(left, name))
                    .unwrap_or(0.0);
                if x + (kern + item.x_advance) * scale > 582.0 {
                    x = 30.0;
                    baseline -= size * 1.5;
                    previous = None;
                }
                if baseline < 40.0 {
                    return Err("specimen exceeds one page; use shorter text".into());
                }
                if previous.is_some() {
                    x += kern * scale;
                }
                let glyph_path = Affine::translate((
                    x + item.x_offset * scale,
                    baseline + item.y_offset * scale,
                )) * Affine::scale(scale)
                    * path(name)?;
                paths.push(json!({"d":glyph_path.to_svg()}));
                x += item.x_advance * scale;
                previous = Some(name);
            }
            baseline -= size * 1.5;
        }
        baseline -= 32.0;
    }
    Ok(json!({"version":1,"width":612,"height":792,"paths":paths,"labels":labels}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::project::SourceInput;
    use kurbo::Shape as _;

    #[test]
    fn live_kerning_changes_positioned_outlines_in_the_scene() {
        let mut font = norad::Font::new();
        for name in [".notdef", "A", "V"] {
            let mut glyph = norad::Glyph::new(name);
            if let Some(codepoint) = name.chars().next().filter(|_| name.len() == 1) {
                glyph.codepoints.insert(codepoint);
            }
            font.default_layer_mut().insert_glyph(glyph);
        }
        for name in ["A", "V"] {
            let glyph = font.get_glyph_mut(name).unwrap();
            glyph.width = 600.0;
            glyph.contours.push(norad::Contour::new(
                [(0.0, 0.0), (250.0, 700.0), (500.0, 0.0)]
                    .into_iter()
                    .map(|(x, y)| {
                        norad::ContourPoint::new(x, y, norad::PointType::Line, false, None, None)
                    })
                    .collect(),
                None,
            ));
        }
        let specimen = |font: &norad::Font| {
            let project =
                Project::from_source(SourceInput::from_font(font.clone(), "Kerning.ufo".into()))
                    .expect("valid source fixture");
            specimen_project(&project, SourceId(0), "AV").unwrap()
        };
        let before = specimen(&font);
        font.kerning
            .entry(norad::Name::new("A").unwrap())
            .or_default()
            .insert(norad::Name::new("V").unwrap(), -40.0);
        let after = specimen(&font);
        let x = |v: &Value| {
            kurbo::BezPath::from_svg(v["paths"][1]["d"].as_str().unwrap())
                .unwrap()
                .bounding_box()
                .x0
        };
        assert!((x(&after) - x(&before) + 40.0 * 18.0 / 1000.0).abs() < 1e-6);
        assert_eq!(before["width"], 612);
        assert_eq!(before["height"], 792);
    }

    #[test]
    fn composite_grayscale_underlays_rejects_png_decompression_bomb_header() {
        use base64::Engine as _;

        // Build a valid tiny base canvas PNG (4x4 white).
        let mut base_png = Vec::new();
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 255, 255, 255]));
        img.write_to(
            &mut std::io::Cursor::new(&mut base_png),
            image::ImageFormat::Png,
        )
        .expect("encode base PNG");

        // Build a tiny valid PNG claiming 50,000 x 50,000 dimensions (2.5 billion pixels).
        let png_chunk = |kind: &[u8; 4], data: &[u8]| -> Vec<u8> {
            let mut out = Vec::with_capacity(12 + data.len());
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            let mut crc = 0xFFFF_FFFF_u32;
            for &byte in kind.iter().chain(data) {
                crc ^= u32::from(byte);
                for _ in 0..8 {
                    crc = if (crc & 1) != 0 {
                        (crc >> 1) ^ 0xEDB8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            out.extend_from_slice(&(!crc).to_be_bytes());
            out
        };
        let mut bomb_png = Vec::new();
        bomb_png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&50_000_u32.to_be_bytes());
        ihdr.extend_from_slice(&50_000_u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 0, 0, 0, 0]); // 8-bit grayscale
        bomb_png.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
        bomb_png.extend_from_slice(&png_chunk(
            b"IDAT",
            &[
                0x78, 0x01, 0x01, 0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x01,
            ],
        ));
        bomb_png.extend_from_slice(&png_chunk(b"IEND", &[]));

        let scene = json!({"width": 4.0, "height": 4.0});
        let underlays = vec![json!({
            "cell": [0.0, 0.0, 4.0, 4.0],
            "image_to_scene": [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            "bytes_base64": base64::engine::general_purpose::STANDARD.encode(&bomb_png),
        })];

        let err = composite_grayscale_underlays(&base_png, &scene, &underlays)
            .expect_err("must reject 50000x50000 PNG before decoding");
        assert!(
            err.contains("exceed safety limit"),
            "expected dimension limit error, got: {err}"
        );
    }
}
