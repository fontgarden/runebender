// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Image tracing through img2bez, the deterministic autotracer the
//! web editor uses.
//!
//! The legacy [`trace_image`] path uses the web editor's tracing defaults and
//! returns canonical contours ready to install into a document layer.
//! [`trace_image_calibrated`] retains the tracer's structured points and maps
//! the full source image into font coordinates without fitting the ink box.

use std::io::{Cursor, Read as _};
use std::path::Path;

use img2bez::image::{ImageReader, guess_format};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::outline::drawing::{DrawingContour, DrawingPoint, DrawingPointType};

const MAX_TRACE_IMAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_TRACE_IMAGE_EDGE: u32 = 1_024;
const MAX_TRACE_IMAGE_PIXELS: u64 = 262_144;
const TRACE_EM_HEIGHT: f64 = 1_088.0;
const TRACE_IMAGE_SIZE_ERROR: &str = "trace needs 1 to 4194304 encoded image bytes";

/// Explicit mapping from top-left image pixel boundaries into font coordinates.
///
/// Pixel x increases rightward and pixel y increases downward. Pixel (0, 0) is
/// the upper-left image boundary, including any white padding. The font x of
/// that boundary is `font_x_at_left`; `pixel_baseline_y` maps to `font_baseline_y`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceCalibration {
    /// Positive number of font units represented by one image pixel.
    pub font_units_per_pixel: f64,
    /// Pixel y coordinate of the intended baseline, measured from the top boundary.
    pub pixel_baseline_y: f64,
    /// Font x coordinate of the image's left boundary.
    pub font_x_at_left: f64,
    /// Font y coordinate of the intended baseline.
    pub font_baseline_y: f64,
}

impl TraceCalibration {
    fn validate(self, image_height: u32) -> Result<(), String> {
        if !self.font_units_per_pixel.is_finite()
            || !(0.01..=1_024.0).contains(&self.font_units_per_pixel)
        {
            return Err("font units per image pixel must be finite and within 0.01..=1024".into());
        }
        if !self.pixel_baseline_y.is_finite()
            || !(0.0..=f64::from(image_height)).contains(&self.pixel_baseline_y)
        {
            return Err("pixel baseline must be finite and inside the image".into());
        }
        if !self.font_x_at_left.is_finite()
            || !self.font_baseline_y.is_finite()
            || self.font_x_at_left.abs() > 1_000_000.0
            || self.font_baseline_y.abs() > 1_000_000.0
        {
            return Err("font placement must be finite and within one million units".into());
        }
        Ok(())
    }
}

/// Detached traced geometry and the exact image placement used to create it.
///
/// The SHA-256 digest identifies the original encoded image bytes. The contour
/// points retain img2bez's order, segment roles, extrema, and smooth flags.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CalibratedTrace {
    /// SHA-256 of the encoded image passed to the tracer.
    pub image_sha256: String,
    /// Original image width in pixels, including padding.
    pub image_width_px: u32,
    /// Original image height in pixels, including padding.
    pub image_height_px: u32,
    /// Exact placement of original pixel boundaries in font coordinates.
    pub calibration: TraceCalibration,
    /// Whether light pixels were treated as ink.
    pub invert: bool,
    /// Selected deterministic img2bez tracing profile.
    pub tracer: String,
    /// SHA-256 of the pinned dependency lockfile used by the tracer build.
    pub cargo_lock_sha256: String,
    /// Detached ordinary contours in font coordinates.
    pub contours: Vec<DrawingContour>,
}

/// Trace one bounded image using an explicit pixel-to-font calibration.
///
/// This leaves the canonical document unchanged. It traces at img2bez's normal
/// em scale, then transforms every stored point using the full image dimensions.
/// It never fits ink bounds to a target height or discards source padding.
pub fn trace_image_calibrated(
    image_bytes: &[u8],
    calibration: TraceCalibration,
    invert: bool,
) -> Result<CalibratedTrace, String> {
    use img2bez::PointKind;
    let (width, height) = trace_image_dimensions(image_bytes)?;
    calibration.validate(height)?;

    let mut options = img2bez::TraceOptions::for_profile(img2bez::Profile::Wild);
    options.verbose = false;
    options.invert = invert;
    options.em_height = TRACE_EM_HEIGHT;
    let outline = img2bez::trace(image_bytes, &options)
        .map_err(|error| format!("img2bez trace failed: {error}"))?;
    let factor = calibration.font_units_per_pixel * f64::from(height) / TRACE_EM_HEIGHT;
    let vertical_offset = calibration.font_baseline_y
        + calibration.font_units_per_pixel * (calibration.pixel_baseline_y - f64::from(height));
    let placed = outline
        .scaled(factor)
        .translated(calibration.font_x_at_left, vertical_offset);
    let contours = placed
        .contours
        .into_iter()
        .map(|contour| DrawingContour {
            points: contour
                .points
                .into_iter()
                .map(|point| DrawingPoint {
                    x: point.x,
                    y: point.y,
                    kind: match point.kind {
                        PointKind::Move => DrawingPointType::Move,
                        PointKind::Line => DrawingPointType::Line,
                        PointKind::Curve => DrawingPointType::Curve,
                        PointKind::QCurve => DrawingPointType::Qcurve,
                        PointKind::OffCurve => DrawingPointType::Offcurve,
                    },
                    smooth: point.smooth,
                })
                .collect(),
        })
        .collect::<Vec<_>>();
    let generated = contours.iter().map(Into::into).collect::<Vec<_>>();
    crate::font::generated::validate_contours(&generated)
        .map_err(|error| format!("calibrated trace geometry: {error}"))?;
    Ok(CalibratedTrace {
        image_sha256: format!("sha256:{:x}", Sha256::digest(image_bytes)),
        image_width_px: width,
        image_height_px: height,
        calibration,
        invert,
        tracer: "img2bez/wild".into(),
        cargo_lock_sha256: env!("RUNEBENDER_CARGO_LOCK_SHA256").into(),
        contours,
    })
}

fn image_dimensions(image_bytes: &[u8]) -> Result<(u32, u32), String> {
    let format = guess_format(image_bytes).map_err(|error| format!("image format: {error}"))?;
    ImageReader::with_format(Cursor::new(image_bytes), format)
        .into_dimensions()
        .map_err(|error| format!("image dimensions: {error}"))
}

fn trace_image_dimensions(image_bytes: &[u8]) -> Result<(u32, u32), String> {
    if image_bytes.is_empty() || image_bytes.len() > MAX_TRACE_IMAGE_BYTES {
        return Err(TRACE_IMAGE_SIZE_ERROR.into());
    }
    let (width, height) = image_dimensions(image_bytes)?;
    if width == 0
        || height == 0
        || width > MAX_TRACE_IMAGE_EDGE
        || height > MAX_TRACE_IMAGE_EDGE
        || u64::from(width) * u64::from(height) > MAX_TRACE_IMAGE_PIXELS
    {
        return Err("trace image exceeds 1024-pixel edge or 262144 pixels".into());
    }
    Ok((width, height))
}

/// Where the traced outline lands in the em.
#[derive(Clone, Copy, Debug)]
pub struct TraceConfig {
    /// Height of the band the outline is fitted into, in font units
    /// (normally ascender − descender).
    pub target_height: f64,
    /// Bottom of that band (normally the descender, negative).
    pub y_offset: f64,
    /// Advance width for the traced glyph.
    pub advance: f64,
    /// x of the leftmost ink (the trace's LSB).
    pub lsb: f64,
    /// Trace dark ink on light ground (`false`) or inverted (`true`).
    pub invert: bool,
}

impl Default for TraceConfig {
    fn default() -> Self {
        // The web host's defaults (image_trace.rs there).
        Self {
            target_height: 1088.0,
            y_offset: -256.0,
            advance: 600.0,
            lsb: 64.0,
            invert: false,
        }
    }
}

/// Trace an image into a glyph outline.
///
/// Uses img2bez's `wild` profile, which auto-detects clean renders
/// vs soft scans, with library defaults. This is what the web
/// editor's Autotrace runs.
pub fn trace_image(
    image_bytes: &[u8],
    config: &TraceConfig,
) -> Result<crate::font::ImportedContours, String> {
    trace_image_dimensions(image_bytes)?;
    let mut opts = img2bez::TraceOptions::for_profile(img2bez::Profile::Wild);
    opts.verbose = false;
    opts.em_height = config.target_height.max(1.0);
    opts.invert = config.invert;

    let mut metrics =
        img2bez::FontMetrics::from_target_height(config.target_height.max(1.0), config.y_offset);
    metrics.advance_width = Some(config.advance.max(1.0));
    metrics.lsb = config.lsb;

    let glyph = img2bez::trace_glyph(image_bytes, "traced", &[], &opts, &metrics)
        .map_err(|e| format!("img2bez trace failed: {e}"))?;
    let glyph = norad::Glyph::parse_raw(glyph.to_glif().as_bytes())
        .map_err(|e| format!("parse traced glif: {e}"))?;
    crate::formats::ufo::decode_contours(&glyph.contours)
}

/// Read and trace an image file, limiting the encoded bytes before allocating the whole input.
pub fn trace_image_file(
    path: &Path,
    config: &TraceConfig,
) -> Result<crate::font::ImportedContours, String> {
    let error = |error| format!("{}: {error}", path.display());
    let file = std::fs::File::open(path).map_err(error)?;
    if file.metadata().map_err(error)?.len() > MAX_TRACE_IMAGE_BYTES as u64 {
        return Err(TRACE_IMAGE_SIZE_ERROR.into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_TRACE_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(error)?;
    trace_image(&bytes, config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use img2bez::image;

    fn square_at(width: u32, height: u32, left: u32, top: u32, size: u32) -> Vec<u8> {
        let mut img = image::GrayImage::from_pixel(width, height, image::Luma([255_u8]));
        for y in top..top + size {
            for x in left..left + size {
                img.put_pixel(x, y, image::Luma([0_u8]));
            }
        }
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .expect("encode png");
        out
    }

    fn point_bounds(contours: &[DrawingContour]) -> (f64, f64, f64, f64) {
        let points = contours.iter().flat_map(|contour| &contour.points);
        points.fold(
            (
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ),
            |(min_x, min_y, max_x, max_y), point| {
                (
                    min_x.min(point.x),
                    min_y.min(point.y),
                    max_x.max(point.x),
                    max_y.max(point.y),
                )
            },
        )
    }

    /// A tiny black square on white, as an uncompressed 8x8 PNG made
    /// by the image crate img2bez already links.
    fn square_png() -> Vec<u8> {
        let mut img = image::GrayImage::from_pixel(8, 8, image::Luma([255_u8]));
        for y in 2..6 {
            for x in 2..6 {
                img.put_pixel(x, y, image::Luma([0_u8]));
            }
        }
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .expect("encode png");
        out
    }

    #[test]
    fn traces_a_square_into_contours() {
        let glyph = trace_image(&square_png(), &TraceConfig::default()).expect("trace succeeds");
        assert!(!glyph.is_empty());
    }

    #[test]
    fn empty_bytes_error() {
        assert!(trace_image(&[], &TraceConfig::default()).is_err());
    }

    #[test]
    fn trace_rejects_oversized_images_before_tracing() {
        let configuration = TraceConfig::default();
        let too_many_bytes = vec![0; MAX_TRACE_IMAGE_BYTES + 1];
        assert_eq!(
            trace_image(&too_many_bytes, &configuration).unwrap_err(),
            TRACE_IMAGE_SIZE_ERROR
        );
        for (width, height) in [(1_025, 8), (513, 513)] {
            let compressed = square_at(width, height, 0, 0, 2);
            assert!(compressed.len() < MAX_TRACE_IMAGE_BYTES);
            let error = trace_image(&compressed, &configuration).unwrap_err();
            assert!(
                error.contains("1024-pixel edge or 262144 pixels"),
                "{error}"
            );
        }
    }

    #[test]
    fn calibrated_trace_preserves_padding_scale_translation_and_y_direction() {
        let calibration = TraceCalibration {
            font_units_per_pixel: 2.0,
            pixel_baseline_y: 80.0,
            font_x_at_left: 100.0,
            font_baseline_y: 0.0,
        };
        let first =
            trace_image_calibrated(&square_at(96, 96, 20, 18, 40), calibration, false).unwrap();
        let padded =
            trace_image_calibrated(&square_at(128, 128, 36, 34, 40), calibration, false).unwrap();
        assert_eq!((first.image_width_px, first.image_height_px), (96, 96));
        assert_eq!((padded.image_width_px, padded.image_height_px), (128, 128));
        assert!(first.image_sha256.starts_with("sha256:"));
        assert!(first.cargo_lock_sha256.starts_with("sha256:"));
        assert_eq!(first.tracer, "img2bez/wild");
        assert_ne!(first.image_sha256, padded.image_sha256);
        let (x0, y0, x1, y1) = point_bounds(&first.contours);
        let (px0, py0, px1, py1) = point_bounds(&padded.contours);
        assert!((x0 - 140.0).abs() < 6.0);
        assert!((y0 - 44.0).abs() < 6.0);
        assert!((x1 - 220.0).abs() < 6.0);
        assert!((y1 - 124.0).abs() < 6.0);
        assert!((px0 - x0 - 32.0).abs() < 6.0);
        assert!((px1 - x1 - 32.0).abs() < 6.0);
        assert!((py0 - y0 + 32.0).abs() < 6.0);
        assert!((py1 - y1 + 32.0).abs() < 6.0);
        assert!(((x1 - x0) - (px1 - px0)).abs() < 6.0);
        assert!(((y1 - y0) - (py1 - py0)).abs() < 6.0);
    }

    #[test]
    fn calibrated_trace_rejects_bad_images_and_placements() {
        let image = square_at(96, 96, 20, 18, 40);
        let calibration = TraceCalibration {
            font_units_per_pixel: 2.0,
            pixel_baseline_y: 80.0,
            font_x_at_left: 100.0,
            font_baseline_y: 0.0,
        };
        assert!(trace_image_calibrated(&[], calibration, false).is_err());
        assert!(trace_image_calibrated(b"not an image", calibration, false).is_err());
        assert!(
            trace_image_calibrated(&vec![0; MAX_TRACE_IMAGE_BYTES + 1], calibration, false)
                .is_err()
        );
        assert!(
            trace_image_calibrated(&square_at(513, 513, 20, 18, 40), calibration, false).is_err()
        );
        assert!(
            trace_image_calibrated(
                &image,
                TraceCalibration {
                    font_units_per_pixel: 0.0,
                    ..calibration
                },
                false
            )
            .is_err()
        );
        assert!(
            trace_image_calibrated(
                &image,
                TraceCalibration {
                    font_units_per_pixel: f64::NAN,
                    ..calibration
                },
                false
            )
            .is_err()
        );
        assert!(
            trace_image_calibrated(
                &image,
                TraceCalibration {
                    pixel_baseline_y: 100.0,
                    ..calibration
                },
                false
            )
            .is_err()
        );
        assert!(
            trace_image_calibrated(
                &image,
                TraceCalibration {
                    font_x_at_left: f64::INFINITY,
                    ..calibration
                },
                false
            )
            .is_err()
        );
    }

    #[test]
    fn calibrated_trace_rejects_too_many_generated_contours() {
        let mut image = image::GrayImage::from_pixel(512, 512, image::Luma([255_u8]));
        for row in 0..17 {
            for column in 0..17 {
                for y in row * 28..row * 28 + 12 {
                    for x in column * 28..column * 28 + 12 {
                        image.put_pixel(x, y, image::Luma([0_u8]));
                    }
                }
            }
        }
        let mut bytes = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        let error = trace_image_calibrated(
            &bytes,
            TraceCalibration {
                font_units_per_pixel: 1.0,
                pixel_baseline_y: 256.0,
                font_x_at_left: 0.0,
                font_baseline_y: 0.0,
            },
            false,
        )
        .unwrap_err();
        assert!(error.contains("contour count"), "{error}");
    }
}

/// Which kind of source image a trace is tuned for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TraceProfile {
    /// An unknown raster; a looser fit that detects clean renders and soft scans itself.
    #[default]
    Wild,
    /// A clean, high-resolution source; a tighter fit.
    Clean,
    /// A soft scan or photograph; blurs away the texture of the edge first.
    Photo,
}

impl TraceProfile {
    /// The next profile, in the order a control cycles through them.
    pub fn next(self) -> Self {
        match self {
            Self::Wild => Self::Clean,
            Self::Clean => Self::Photo,
            Self::Photo => Self::Wild,
        }
    }

    /// The profile's short display name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Wild => "Wild",
            Self::Clean => "Clean",
            Self::Photo => "Photo",
        }
    }

    /// Parse a case-insensitive profile name (`"clean"`, `"wild"`, or `"photo"`).
    pub fn from_name(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "clean" => Ok(Self::Clean),
            "wild" => Ok(Self::Wild),
            "photo" => Ok(Self::Photo),
            other => Err(format!(
                "unknown trace profile '{other}'; expected clean, wild, or photo"
            )),
        }
    }

    fn to_img2bez(self) -> img2bez::Profile {
        match self {
            Self::Wild => img2bez::Profile::Wild,
            Self::Clean => img2bez::Profile::Clean,
            Self::Photo => img2bez::Profile::Photo,
        }
    }
}

/// How to read the ink out of a placed image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlacedTraceOptions {
    /// The kind of source image.
    pub profile: TraceProfile,
    /// Trace light pixels as ink.
    pub invert: bool,
    /// Brightness that separates ink from ground, 0 to 255; automatic when `None`.
    pub threshold: Option<u8>,
    /// Land every point on the editor's dot grid instead of the finer design grid.
    pub dot_grid: bool,
}

/// The largest image a placed trace accepts, in pixels.
const MAX_PLACED_IMAGE_PIXELS: u64 = 64_000_000;

/// Trace a whole image where it is placed on the canvas.
///
/// `placement` is a layer image's transform: it maps image space, one unit per pixel with the
/// origin at the lower left corner and y up, to font units. The outline lands on the ink of the
/// image as it is shown, at any size; nothing is fitted into a glyph box. This is how a word or
/// a line of calligraphy is traced. The placement must scale both axes equally and not rotate.
/// `grid_spacing` supplies the edit context's design grid; `dot_grid` overrides it.
pub fn trace_image_placed(
    image_bytes: &[u8],
    placement: kurbo::Affine,
    options: PlacedTraceOptions,
    grid_spacing: f64,
) -> Result<crate::font::ImportedContours, String> {
    crate::formats::ufo::decode_contours(&placed_contours(
        image_bytes,
        placement,
        options,
        grid_spacing,
    )?)
}

fn placed_contours(
    image_bytes: &[u8],
    placement: kurbo::Affine,
    options: PlacedTraceOptions,
    grid_spacing: f64,
) -> Result<Vec<norad::Contour>, String> {
    use img2bez::PointKind;

    if image_bytes.is_empty() {
        return Err("image bytes are empty".into());
    }
    let [scale, skew_y, skew_x, scale_y, dx, dy] = placement.as_coeffs();
    if !placement.as_coeffs().iter().all(|value| value.is_finite())
        || skew_x.abs() > 1e-9
        || skew_y.abs() > 1e-9
        || scale <= 0.0
        || (scale - scale_y).abs() > 1e-6 * scale
    {
        return Err("a placed trace needs an image that is scaled evenly and not rotated".into());
    }
    let (width, height) = image_dimensions(image_bytes)?;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PLACED_IMAGE_PIXELS {
        return Err("a placed trace needs an image of 1 to 64 million pixels".into());
    }

    let mut trace = img2bez::TraceOptions::for_profile(match options.profile {
        TraceProfile::Wild => img2bez::Profile::Wild,
        TraceProfile::Clean => img2bez::Profile::Clean,
        TraceProfile::Photo => img2bez::Profile::Photo,
    });
    trace.verbose = false;
    trace.invert = options.invert;
    if let Some(threshold) = options.threshold {
        trace.threshold = img2bez::ThresholdMethod::Fixed(threshold);
    }
    // The tracer works in font units with the image as tall as it is placed, so its fitting
    // tolerances mean the same thing at any image size.
    trace.em_height = f64::from(height) * scale;
    let outline = img2bez::trace(image_bytes, &trace)
        .map_err(|error| format!("img2bez trace failed: {error}"))?
        .translated(dx, dy);
    let spacing = if options.dot_grid {
        crate::outline::point_ops::DOT_GRID_SPACING
    } else {
        grid_spacing
    };
    let snap = |value| crate::outline::point_ops::snap_to_spacing(value, spacing);
    let contours: Vec<norad::Contour> = outline
        .contours
        .into_iter()
        .map(|contour| {
            norad::Contour::new(
                contour
                    .points
                    .into_iter()
                    .map(|point| {
                        // Land every point on the chosen grid, where edits keep it.
                        norad::ContourPoint::new(
                            snap(point.x),
                            snap(point.y),
                            match point.kind {
                                PointKind::Move => norad::PointType::Move,
                                PointKind::Line => norad::PointType::Line,
                                PointKind::Curve => norad::PointType::Curve,
                                PointKind::QCurve => norad::PointType::QCurve,
                                PointKind::OffCurve => norad::PointType::OffCurve,
                            },
                            point.smooth,
                            None,
                            None,
                        )
                    })
                    .collect(),
                None,
            )
        })
        .collect();
    Ok(contours)
}

#[cfg(test)]
mod placed_tests {
    use super::*;
    use img2bez::image;

    /// A white PNG with one black rectangle, x 40..120 and y 20..60 from the top left.
    fn block_png() -> Vec<u8> {
        let mut image = image::GrayImage::from_pixel(200, 100, image::Luma([255]));
        for y in 20..60 {
            for x in 40..120 {
                image.put_pixel(x, y, image::Luma([0]));
            }
        }
        let mut bytes = Vec::new();
        image::DynamicImage::ImageLuma8(image)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        bytes
    }

    #[test]
    fn a_placed_trace_lands_on_the_ink_where_the_image_is_shown() {
        // 10 font units per pixel, lower left corner of the image at (500, -300)
        let placement = kurbo::Affine::new([10.0, 0.0, 0.0, 10.0, 500.0, -300.0]);
        let options = PlacedTraceOptions {
            profile: TraceProfile::Clean,
            ..Default::default()
        };
        let contours = placed_contours(
            &block_png(),
            placement,
            options,
            crate::outline::point_ops::DEFAULT_GRID_SPACING,
        )
        .unwrap();
        assert_eq!(contours.len(), 1);
        assert_eq!(
            trace_image_placed(
                &block_png(),
                placement,
                options,
                crate::outline::point_ops::DEFAULT_GRID_SPACING
            )
            .unwrap()
            .len(),
            1
        );
        // the block spans x 40..120 px and, from the bottom, y 40..80 px
        let on_curve = contours[0]
            .points
            .iter()
            .filter(|point| point.typ != norad::PointType::OffCurve);
        let (mut x0, mut x1, mut y0, mut y1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
        for point in on_curve {
            (x0, x1) = (x0.min(point.x), x1.max(point.x));
            (y0, y1) = (y0.min(point.y), y1.max(point.y));
        }
        let near = |a: f64, b: f64| (a - b).abs() <= 12.0;
        assert!(near(x0, 900.0) && near(x1, 1700.0), "x {x0}..{x1}");
        assert!(near(y0, 100.0) && near(y1, 500.0), "y {y0}..{y1}");
    }

    #[test]
    fn a_placed_trace_lands_on_the_design_grid() {
        let spacing = 3.0;
        let placement = kurbo::Affine::new([3.7, 0.0, 0.0, 3.7, 11.0, -7.0]);
        let options = PlacedTraceOptions {
            profile: TraceProfile::Clean,
            ..Default::default()
        };
        for contour in placed_contours(&block_png(), placement, options, spacing).unwrap() {
            for point in contour.points {
                assert_eq!(point.x % spacing, 0.0, "{}", point.x);
                assert_eq!(point.y % spacing, 0.0, "{}", point.y);
            }
        }
    }

    #[test]
    fn a_dot_grid_trace_lands_on_the_dot_grid() {
        let spacing = crate::outline::point_ops::DOT_GRID_SPACING;
        let placement = kurbo::Affine::new([3.7, 0.0, 0.0, 3.7, 11.0, -7.0]);
        let options = PlacedTraceOptions {
            profile: TraceProfile::Clean,
            dot_grid: true,
            ..Default::default()
        };
        let contours = placed_contours(
            &block_png(),
            placement,
            options,
            crate::outline::point_ops::DEFAULT_GRID_SPACING,
        )
        .unwrap();
        assert!(!contours.is_empty());
        for contour in contours {
            for point in contour.points {
                assert_eq!(point.x % spacing, 0.0, "{}", point.x);
                assert_eq!(point.y % spacing, 0.0, "{}", point.y);
            }
        }
    }

    #[test]
    fn a_rotated_or_uneven_placement_is_refused() {
        let uneven = kurbo::Affine::new([10.0, 0.0, 0.0, 12.0, 0.0, 0.0]);
        assert!(
            trace_image_placed(&block_png(), uneven, PlacedTraceOptions::default(), 1.0).is_err()
        );
        let turned = kurbo::Affine::rotate(0.3);
        assert!(
            trace_image_placed(&block_png(), turned, PlacedTraceOptions::default(), 1.0).is_err()
        );
    }
}

/// Maximum encoded size for a draft image or batch contact sheet (16 MiB).
const MAX_DRAFT_IMAGE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum pixel count for a draft sheet before cropping individual cells.
const MAX_DRAFT_SHEET_PIXELS: u64 = 16_777_216;
/// Chroma threshold above which a pixel is treated as a colored non-ink guide line.
const COLORED_GUIDE_CHROMA_THRESHOLD: u8 = 35;
/// Luminance threshold separating dark ink from light background.
const INK_LUMA_THRESHOLD: u8 = 180;

/// Known vertical ink bounds of a reference glyph in font units.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReferenceVerticalBounds {
    /// Bottom of the reference glyph's ink in font units (for example, `0.0` for `H`).
    pub min_y: f64,
    /// Top of the reference glyph's ink in font units (for example, `700.0` for `H`).
    pub max_y: f64,
}

impl ReferenceVerticalBounds {
    fn validate(self, label: &str) -> Result<f64, String> {
        let height = self.max_y - self.min_y;
        if !self.min_y.is_finite() || !self.max_y.is_finite() || height <= 1.0 {
            return Err(format!(
                "{label} reference vertical bounds must have max_y > min_y + 1"
            ));
        }
        Ok(height)
    }
}

/// Options for tracing a single isolated glyph image into a target vertical band.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SingleTraceOptions {
    /// `img2bez` profile tuned for clean renders, scans, or photos.
    pub profile: TraceProfile,
    /// Trace light pixels as ink.
    pub invert: bool,
    /// Remove colored guide lines (cyan, magenta, blue, red) before tracing.
    pub filter_colored_guides: bool,
    /// Target font y for the bottom of the glyph's ink.
    pub band_bottom: f64,
    /// Target font y for the top of the glyph's ink.
    pub band_top: f64,
    /// Left sidebearing in font units.
    pub lsb: f64,
    /// Right sidebearing in font units.
    pub rsb: f64,
}

impl Default for SingleTraceOptions {
    fn default() -> Self {
        Self {
            profile: TraceProfile::Clean,
            invert: false,
            filter_colored_guides: true,
            band_bottom: 0.0,
            band_top: 700.0,
            lsb: 64.0,
            rsb: 64.0,
        }
    }
}

/// Options for tracing the middle glyph of a calibrated 3-glyph strip `[left] [target] [right]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StripTraceOptions {
    /// `img2bez` profile tuned for clean renders, scans, or photos.
    pub profile: TraceProfile,
    /// Trace light pixels as ink.
    pub invert: bool,
    /// Remove colored guide lines before segmenting and tracing.
    pub filter_colored_guides: bool,
    /// Left sidebearing assigned to the traced target glyph.
    pub lsb: f64,
    /// Right sidebearing assigned to the traced target glyph.
    pub rsb: f64,
    /// Known vertical ink bounds of the left flanking reference glyph.
    pub left_reference: ReferenceVerticalBounds,
    /// Known vertical ink bounds of the right flanking reference glyph.
    pub right_reference: ReferenceVerticalBounds,
}

/// One target cell inside a batch contact sheet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SheetCellSpec {
    /// Zero-based row index from the top of the grid.
    pub row: u32,
    /// Zero-based column index from the left of the grid.
    pub col: u32,
    /// Destination glyph name for this cell.
    pub glyph: String,
    /// Left sidebearing in font units.
    pub lsb: f64,
    /// Right sidebearing in font units.
    pub rsb: f64,
}

/// Options for batch-tracing a grid contact sheet of generated glyphs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContactSheetTraceOptions {
    /// `img2bez` profile tuned for clean renders, scans, or photos.
    pub profile: TraceProfile,
    /// Trace light pixels as ink.
    pub invert: bool,
    /// Remove colored guide lines (such as cyan cell borders and baselines) before tracing.
    pub filter_colored_guides: bool,
    /// Number of rows in the contact sheet grid.
    pub rows: u32,
    /// Number of columns in the contact sheet grid.
    pub cols: u32,
    /// Uniform outer margin around the grid, in pixels.
    pub margin_px: u32,
    /// Inner inset trimmed from each cell edge to avoid border ink, in pixels.
    pub cell_inset_px: u32,
    /// Baseline y inside each cell as a fraction from the cell top (`0.0..1.0`).
    pub baseline_ratio: f64,
    /// Cap height as a fraction of cell height (`0.0..1.0`).
    pub cap_height_ratio: f64,
    /// Font cap height in font units.
    pub cap_height: f64,
    /// Optional reference cell `(row, col, vertical_bounds)` inside the sheet for exact calibration.
    pub reference_cell: Option<(u32, u32, ReferenceVerticalBounds)>,
}

impl Default for ContactSheetTraceOptions {
    fn default() -> Self {
        Self {
            profile: TraceProfile::Clean,
            invert: false,
            filter_colored_guides: true,
            rows: 2,
            cols: 2,
            margin_px: 0,
            cell_inset_px: 4,
            baseline_ratio: 0.75,
            cap_height_ratio: 0.55,
            cap_height: 700.0,
            reference_cell: None,
        }
    }
}

/// Output contour topology mode used by the draft tracer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TraceModeChoice {
    /// Normal corners, straight lines, and curves.
    Default,
    /// Smooth organic curves with sharp-corner preservation and G2 fairing.
    #[default]
    Organic,
    /// Balanced structural corners and straight H/V stems paired with G2 curve fairing.
    Balanced,
    /// Periodic natural cubic G2 spline with all smooth curves and zero corners.
    SmoothG2,
    /// Polygonal outline using only straight line segments.
    LineOnly,
}

impl TraceModeChoice {
    /// Canonical lowercase name for CLI flags and serialized metadata.
    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Organic => "organic",
            Self::Balanced => "balanced",
            Self::SmoothG2 => "smooth-g2",
            Self::LineOnly => "line-only",
        }
    }

    /// Parse a case-insensitive trace mode name.
    pub fn from_name(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "default" => Ok(Self::Default),
            "organic" | "smooth" => Ok(Self::Organic),
            "balanced" | "geometric" => Ok(Self::Balanced),
            "smooth-g2" | "smooth_g2" | "g2" => Ok(Self::SmoothG2),
            "line-only" | "line_only" => Ok(Self::LineOnly),
            other => Err(format!(
                "unknown trace mode '{other}'; expected default, organic, balanced, smooth-g2, or line-only"
            )),
        }
    }

    fn to_img2bez(self) -> img2bez::TraceMode {
        match self {
            Self::Default => img2bez::TraceMode::Default,
            Self::Organic | Self::Balanced => img2bez::TraceMode::Smooth,
            Self::SmoothG2 => img2bez::TraceMode::SmoothG2,
            Self::LineOnly => img2bez::TraceMode::LineOnly,
        }
    }
}

fn default_true() -> bool {
    true
}

/// Quality and post-trace fairing controls shared across draft tracing modes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TraceQualityOptions {
    /// Output curve topology mode.
    pub mode: TraceModeChoice,
    /// Minimum tangent turn angle in degrees that keeps a sharp corner in [`TraceModeChoice::Organic`] or [`TraceModeChoice::Balanced`].
    ///
    /// Defaults to `180.0` so every point stays smooth with zero corners.
    pub smooth_keep_corner_deg: f64,
    /// Upscale low-resolution crops and deconvolve ink-bled valleys before tracing.
    pub recover_valleys: bool,
    /// Allow `0.5` half-integer off-curve fallback on tiny micro-handles when no integer pair keeps `< 0.45°` G1 collinearity.
    pub allow_off_grid_handles: bool,
    /// Optional target x-height in font units for snapping flat or serifed tops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_x_height: Option<f64>,
    /// Optional target cap height in font units for snapping flat or serifed tops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_cap_height: Option<f64>,
    /// Snap flat/serif stem tops and flat feet onto calibrated metric lines (`0`, `x_height`, `cap_height`).
    #[serde(default = "default_true")]
    pub snap_to_metrics: bool,
    /// Design standard governing coordinate grid (`8/2` dyadic for `FontGarden`, `1` integer for `GoogleFonts`).
    #[serde(default)]
    pub standard: crate::font::standard::DesignStandard,
    /// Orthogonal outline styling preference (`organic`, `geometric`, `chamfered`, `monoline`).
    #[serde(default)]
    pub design_style: crate::font::standard::DesignStyle,
}

impl Default for TraceQualityOptions {
    fn default() -> Self {
        Self {
            mode: TraceModeChoice::Organic,
            smooth_keep_corner_deg: 180.0,
            recover_valleys: false,
            allow_off_grid_handles: false,
            target_x_height: None,
            target_cap_height: None,
            snap_to_metrics: true,
            standard: crate::font::standard::DesignStandard::default(),
            design_style: crate::font::standard::DesignStyle::default(),
        }
    }
}

impl TraceQualityOptions {
    /// Backwards-compatible quality settings matching legacy `Clean` / `Wild` / `Photo` draft traces.
    pub fn legacy_for_profile(_profile: TraceProfile) -> Self {
        Self {
            mode: TraceModeChoice::Default,
            smooth_keep_corner_deg: 180.0,
            recover_valleys: false,
            allow_off_grid_handles: false,
            target_x_height: None,
            target_cap_height: None,
            snap_to_metrics: false,
            standard: crate::font::standard::DesignStandard::default(),
            design_style: crate::font::standard::DesignStyle::default(),
        }
    }

    /// Default quality settings tuned for cropped historical or printed specimens.
    pub fn specimen_default() -> Self {
        Self {
            mode: TraceModeChoice::Organic,
            smooth_keep_corner_deg: 180.0,
            recover_valleys: false,
            allow_off_grid_handles: false,
            target_x_height: None,
            target_cap_height: None,
            snap_to_metrics: true,
            standard: crate::font::standard::DesignStandard::default(),
            design_style: crate::font::standard::DesignStyle::default(),
        }
    }

    /// Apply a [`crate::font::standard::DesignStyle`] to this quality configuration.
    pub fn apply_design_style(&mut self, style: crate::font::standard::DesignStyle) {
        use crate::font::standard::DesignStyle;

        self.design_style = style;
        match style {
            DesignStyle::Organic | DesignStyle::Monoline => {
                self.mode = TraceModeChoice::Organic;
                self.smooth_keep_corner_deg = 180.0;
            }
            DesignStyle::Geometric | DesignStyle::Chamfered => {
                self.mode = TraceModeChoice::Balanced;
                self.smooth_keep_corner_deg = 65.0;
            }
        }
    }

    /// Build quality settings for an explicit [`crate::font::standard::DesignStandard`] and
    /// [`crate::font::standard::DesignStyle`].
    pub fn for_standard_and_style(
        standard: crate::font::standard::DesignStandard,
        style: crate::font::standard::DesignStyle,
        is_specimen: bool,
    ) -> Self {
        let mut quality = if is_specimen {
            Self::specimen_default()
        } else {
            Self::default()
        };
        quality.standard = standard;
        quality.allow_off_grid_handles = standard.spec().grid.allow_off_grid_handles;
        quality.apply_design_style(style);
        quality
    }
}

/// Options for tracing a cropped glyph directly from a calibrated specimen sheet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpecimenCropOptions {
    /// `img2bez` profile tuned for clean renders, scans, or photos.
    pub profile: TraceProfile,
    /// Trace light pixels as ink.
    pub invert: bool,
    /// Remove colored guide lines before tracing.
    pub filter_colored_guides: bool,
    /// Target crop rectangle `[x, y, width, height]` in source sheet pixels.
    pub crop_px: [u32; 4],
    /// Neighbor glyph rectangles `[x, y, width, height]` in sheet pixels whose leaked ink is masked out.
    pub sibling_boxes_px: Vec<[u32; 4]>,
    /// Baseline y coordinate in source sheet pixels, measured from the top edge.
    pub pixel_baseline_y_in_sheet: f64,
    /// Specimen scale in pixels per font unit (so `font_units_per_pixel = 1.0 / px_per_upm`).
    pub px_per_upm: f64,
    /// Left sidebearing assigned to the traced glyph.
    pub lsb: f64,
    /// Right sidebearing assigned to the traced glyph.
    pub rsb: f64,
    /// Curve mode, valley deconvolution, and G2 fairing controls.
    pub quality: TraceQualityOptions,
    /// Optional high-resolution restored master image bytes (for example from Nano Banana),
    /// automatically calibrated to the raw specimen crop's exact font-unit vertical bounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored_image_bytes: Option<Vec<u8>>,
}

impl Default for SpecimenCropOptions {
    fn default() -> Self {
        Self {
            profile: TraceProfile::Photo,
            invert: false,
            filter_colored_guides: true,
            crop_px: [0, 0, 0, 0],
            sibling_boxes_px: Vec::new(),
            pixel_baseline_y_in_sheet: 0.0,
            px_per_upm: 0.125,
            lsb: 64.0,
            rsb: 64.0,
            quality: TraceQualityOptions::specimen_default(),
            restored_image_bytes: None,
        }
    }
}

/// Geometric quality audit of a traced glyph's contours.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurveAuditReport {
    /// Number of contours in the glyph.
    pub contour_count: usize,
    /// Total number of on-curve points across all contours.
    pub on_curve_count: usize,
    /// Total number of off-curve control points across all contours.
    pub off_curve_count: usize,
    /// Number of straight line segments (`Line` on-curve points).
    pub line_segment_count: usize,
    /// Number of sharp corner points (`!point.smooth` on-curve points).
    pub corner_count: usize,
    /// Number of smooth points whose incoming and outgoing tangents differ by more than `0.515` degrees.
    pub kink_count: usize,
    /// Number of smooth points with a curvature jump exceeding `5%` or an uninflected sign flip.
    pub g1_jump_count: usize,
    /// Number of adjacent smooth on-curve point pairs closer than the contour's bunching threshold.
    pub bunched_node_count: usize,
    /// Number of smooth local X/Y extrema whose handles deviate from exact H/V by more than `0.5` font units.
    pub non_hv_extrema_count: usize,
    /// Number of smooth nodes with a severe handle length ratio (`> 3.5`) or cubic segments (`chord >= 24.0`) with a collapsed handle (`< 0.12 * chord`).
    #[serde(default)]
    pub collapsed_handle_count: usize,
    /// Number of smooth nodes with a severe relative curvature jump (`> 0.35` where `max(|k_in|, |k_out|) >= 5e-4`).
    #[serde(default)]
    pub severe_g2_break_count: usize,
    /// Even-odd filled-mask `IoU` (`0..=1000` permille) between traced contours and the thresholded grayscale crop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raster_iou_permille: Option<u32>,
    /// Rounded maximum distance in font units between sampled contour points and the sub-pixel 50%-ink iso-contour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_boundary_error_units: Option<u32>,
    /// Number of Bezier segments whose sampled points deviate by more than `12.0` font units from the sub-pixel 50%-ink iso-contour.
    #[serde(default)]
    pub mismatch_segment_count: usize,
    /// Number of contour self-intersections (non-adjacent polyline crossings and intra-cubic loops/cusps).
    #[serde(default)]
    pub self_intersection_count: usize,
    /// Number of cubic segments violating the Magic Triangle rule (crossed handles, tangent-apex overshoot, or retrograde handles).
    #[serde(default)]
    pub magic_triangle_violation_count: usize,
}

/// One traced draft glyph ready to stage into a proposal layer.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TracedGlyphDraft {
    /// Target glyph name.
    pub glyph: String,
    /// Traced contours in font coordinates.
    pub contours: Vec<DrawingContour>,
    /// Estimated advance width in font units (`ink_width + lsb + rsb`).
    pub width: f64,
    /// Pixel-to-font calibration applied to the cropped cell.
    pub calibration: TraceCalibration,
    /// Optional horizontal font-units-per-pixel override when a restored master is registered anisotropically in X.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_units_per_pixel_x: Option<f64>,
    /// Cropped cell rectangle `[x, y, width, height]` in source image pixels.
    pub cell_bounds_px: [u32; 4],
    /// Geometric quality metrics computed on `contours`.
    pub curve_audit: CurveAuditReport,
}

impl TracedGlyphDraft {
    /// Affine transform placing the cropped cell PNG (`cell_bounds_px`) under the traced contours.
    pub fn layer_image_transform(&self) -> kurbo::Affine {
        let sx = self
            .font_units_per_pixel_x
            .unwrap_or(self.calibration.font_units_per_pixel);
        let sy = self.calibration.font_units_per_pixel;
        let tx = self.calibration.font_x_at_left;
        let ty = self.calibration.font_baseline_y
            + sy * (self.calibration.pixel_baseline_y - f64::from(self.cell_bounds_px[3]));
        kurbo::Affine::new([sx, 0.0, 0.0, sy, tx, ty])
    }
}

/// Extract the grayscale PNG for a traced cell rectangle, ready to install as a `LayerImage` underlay.
pub fn extract_calibrated_crop_png(
    image_bytes: &[u8],
    cell_bounds_px: [u32; 4],
    filter_colored_guides: bool,
    invert: bool,
) -> Result<Vec<u8>, String> {
    extract_calibrated_crop_png_masked(
        image_bytes,
        cell_bounds_px,
        &[],
        filter_colored_guides,
        invert,
    )
}

/// Extract the grayscale PNG for a traced cell rectangle while masking out leaked sibling ink.
pub fn extract_calibrated_crop_png_masked(
    image_bytes: &[u8],
    cell_bounds_px: [u32; 4],
    sibling_boxes_px: &[[u32; 4]],
    filter_colored_guides: bool,
    invert: bool,
) -> Result<Vec<u8>, String> {
    let gray = decode_ink_gray(image_bytes, filter_colored_guides, invert)?;
    let clamped = clamp_crop_rect(cell_bounds_px, gray.width(), gray.height())?;
    let sub = mask_sibling_ink(&gray, clamped, sibling_boxes_px, invert)?;
    let mut png_bytes = Vec::new();
    sub.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .map_err(|error| format!("encode crop png: {error}"))?;
    Ok(png_bytes)
}

fn clamp_crop_rect(rect: [u32; 4], width: u32, height: u32) -> Result<[u32; 4], String> {
    let [rx, ry, rw, rh] = rect;
    if rw == 0 || rh == 0 || rx >= width || ry >= height {
        return Err("empty or out-of-bounds trace crop region".into());
    }
    let cw = rw.min(width - rx);
    let ch = rh.min(height - ry);
    if cw == 0 || ch == 0 {
        return Err("empty trace crop region".into());
    }
    Ok([rx, ry, cw, ch])
}

/// Read an image file for draft or contact-sheet tracing, bounded to 16 MiB.
pub fn read_draft_image_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let error = |error| format!("{}: {error}", path.display());
    let file = std::fs::File::open(path).map_err(error)?;
    if file.metadata().map_err(error)?.len() > MAX_DRAFT_IMAGE_BYTES as u64 {
        return Err(format!(
            "draft image exceeds {} bytes",
            MAX_DRAFT_IMAGE_BYTES
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_DRAFT_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(error)?;
    if bytes.is_empty() || bytes.len() > MAX_DRAFT_IMAGE_BYTES {
        return Err(format!(
            "draft image needs 1 to {} encoded bytes",
            MAX_DRAFT_IMAGE_BYTES
        ));
    }
    Ok(bytes)
}

/// Decode an image into grayscale while optionally wiping colored non-ink guide lines to white.
fn decode_ink_gray(
    image_bytes: &[u8],
    filter_colored_guides: bool,
    invert: bool,
) -> Result<image::GrayImage, String> {
    if image_bytes.is_empty() || image_bytes.len() > MAX_DRAFT_IMAGE_BYTES {
        return Err(format!(
            "draft image needs 1 to {} encoded bytes",
            MAX_DRAFT_IMAGE_BYTES
        ));
    }
    let (width, height) = image_dimensions(image_bytes)?;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_DRAFT_SHEET_PIXELS {
        return Err("draft image dimensions must be between 1 and 16777216 pixels".into());
    }
    let format = guess_format(image_bytes).map_err(|error| format!("image format: {error}"))?;
    let decoded = ImageReader::with_format(Cursor::new(image_bytes), format)
        .decode()
        .map_err(|error| format!("decode draft image: {error}"))?;
    let rgba = decoded.to_rgba8();
    let mut gray = image::GrayImage::new(width, height);
    let bg = if invert { 0_u8 } else { 255_u8 };
    for (x, y, pixel) in rgba.enumerate_pixels() {
        let [r, g, b, a] = pixel.0;
        if a < 16 {
            gray.put_pixel(x, y, image::Luma([bg]));
            continue;
        }
        // Composite over white/black background so transparent PNGs behave predictably.
        let alpha = u16::from(a);
        let inv = 255 - alpha;
        let bg16 = u16::from(bg);
        let rc = ((u16::from(r) * alpha + bg16 * inv) / 255) as u8;
        let gc = ((u16::from(g) * alpha + bg16 * inv) / 255) as u8;
        let bc = ((u16::from(b) * alpha + bg16 * inv) / 255) as u8;
        if filter_colored_guides {
            let max_c = rc.max(gc).max(bc);
            let min_c = rc.min(gc).min(bc);
            if max_c.saturating_sub(min_c) > COLORED_GUIDE_CHROMA_THRESHOLD {
                gray.put_pixel(x, y, image::Luma([bg]));
                continue;
            }
        }
        let luma = ((u32::from(rc) * 77 + u32::from(gc) * 150 + u32::from(bc) * 29) >> 8) as u8;
        gray.put_pixel(x, y, image::Luma([luma]));
    }
    Ok(gray)
}

/// A horizontal text-line band detected in a scanned specimen sheet, in original image pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecimenLineBand {
    /// Top pixel row (inclusive) in original image coordinates.
    pub top_px: u32,
    /// Bottom pixel row (exclusive) in original image coordinates.
    pub bottom_px: u32,
    /// Estimated typographic baseline row in original image coordinates.
    pub baseline_px: u32,
}

/// A detected character-shape bounding box in original image pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecimenCharBox {
    /// Bounding rectangle `[x, y, width, height]` in original image pixels.
    pub rect_px: [u32; 4],
    /// Zero-based index into [`SpecimenScanSummary::lines`].
    pub line_index: usize,
}

/// Fast ink-band summary extracted from a dropped specimen sheet before AI analysis begins.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecimenScanSummary {
    /// Original specimen width in pixels.
    #[serde(default)]
    pub image_width_px: u32,
    /// Original specimen height in pixels.
    #[serde(default)]
    pub image_height_px: u32,
    /// Number of horizontal text-line bands detected in the specimen.
    pub detected_lines: usize,
    /// Estimated count of contiguous character shapes across all detected lines.
    pub estimated_glyphs: usize,
    /// Median height of detected text-line bands, scaled back to original image pixels.
    pub median_line_height_px: u32,
    /// Detected horizontal text-line bands in reading order (top to bottom).
    #[serde(default)]
    pub lines: Vec<SpecimenLineBand>,
    /// Detected character bounding boxes in reading order (line by line, left to right).
    #[serde(default)]
    pub char_boxes: Vec<SpecimenCharBox>,
}

/// Scan a raster specimen sheet for horizontal text lines and character-shape count.
///
/// Large sheets are downscaled proportionally to a 2000-pixel maximum edge so the
/// scan completes in a few milliseconds on a background thread.
/// Line bands, baselines, and character bounding boxes are scaled back to the
/// original image dimensions.
pub fn scan_specimen_overview(image_bytes: &[u8]) -> Result<SpecimenScanSummary, String> {
    const MAX_SCAN_EDGE: u32 = 2_000;
    const MIN_LINE_HEIGHT_PX: u32 = 8;
    const MAX_ROW_GAP_PX: u32 = 1;
    const MIN_GLYPH_RUN_WIDTH_PX: u32 = 2;
    const SCAN_INK_LUMA: u8 = 128;

    let decoded = decode_ink_gray(image_bytes, true, false)?;
    let orig_width = decoded.width();
    let orig_height = decoded.height();
    let max_edge = orig_width.max(orig_height);
    let (working, width_scale, height_scale) = if max_edge > MAX_SCAN_EDGE {
        let ratio = f64::from(MAX_SCAN_EDGE) / f64::from(max_edge);
        let scaled_w = ((f64::from(orig_width) * ratio).round() as u32).max(1);
        let scaled_h = ((f64::from(orig_height) * ratio).round() as u32).max(1);
        let resized = image::imageops::resize(
            &decoded,
            scaled_w,
            scaled_h,
            image::imageops::FilterType::Triangle,
        );
        (
            resized,
            f64::from(orig_width) / f64::from(scaled_w),
            f64::from(orig_height) / f64::from(scaled_h),
        )
    } else {
        (decoded, 1.0, 1.0)
    };

    let width = working.width();
    let height = working.height();
    let min_row_ink = (width as usize / 250).max(3);

    let mut row_ink = Vec::with_capacity(height as usize);
    let mut raw_bands: Vec<(u32, u32)> = Vec::new();
    let mut current_band: Option<(u32, u32)> = None;
    for y in 0..height {
        let mut ink = 0_usize;
        for x in 0..width {
            if working.get_pixel(x, y).0[0] < SCAN_INK_LUMA {
                ink += 1;
            }
        }
        row_ink.push(ink);
        if ink >= min_row_ink {
            match current_band {
                Some((start, last)) if y <= last + MAX_ROW_GAP_PX + 1 => {
                    current_band = Some((start, y));
                }
                Some((start, last)) => {
                    if last - start + 1 >= MIN_LINE_HEIGHT_PX {
                        raw_bands.push((start, last));
                    }
                    current_band = Some((y, y));
                }
                None => {
                    current_band = Some((y, y));
                }
            }
        }
    }
    if let Some((start, last)) = current_band
        && last - start + 1 >= MIN_LINE_HEIGHT_PX
    {
        raw_bands.push((start, last));
    }

    // Split vertically touching lines (such as descenders brushing the next line's cap tops)
    // whenever a deep interior row-ink valley separates two strong line peaks.
    let mut bands: Vec<(u32, u32)> = Vec::with_capacity(raw_bands.len() + 2);
    let mut stack: Vec<(u32, u32)> = raw_bands.into_iter().rev().collect();
    while let Some((start, end)) = stack.pop() {
        let span = end - start + 1;
        let mut split_at: Option<u32> = None;
        if span >= MIN_LINE_HEIGHT_PX * 3 {
            let lo = start + MIN_LINE_HEIGHT_PX;
            let hi = end - MIN_LINE_HEIGHT_PX;
            let mut best_valley = usize::MAX;
            for v in lo..=hi {
                let valley = row_ink[v as usize];
                if valley >= best_valley {
                    continue;
                }
                let left_peak = row_ink[start as usize..v as usize]
                    .iter()
                    .copied()
                    .max()
                    .unwrap_or(0);
                let right_peak = row_ink[(v + 1) as usize..=end as usize]
                    .iter()
                    .copied()
                    .max()
                    .unwrap_or(0);
                let min_peak = left_peak.min(right_peak);
                if min_peak >= min_row_ink * 4 && valley.saturating_mul(6) <= min_peak {
                    best_valley = valley;
                    split_at = Some(v);
                }
            }
        }
        if let Some(v) = split_at {
            if end > v && end - (v + 1) + 1 >= MIN_LINE_HEIGHT_PX {
                stack.push((v + 1, end));
            }
            if v > start && (v - 1) - start + 1 >= MIN_LINE_HEIGHT_PX {
                stack.push((start, v - 1));
            }
        } else {
            bands.push((start, end));
        }
    }

    let mut band_heights: Vec<u32> = bands.iter().map(|&(s, e)| e - s + 1).collect();
    band_heights.sort_unstable();
    let median_scaled_h = if band_heights.is_empty() {
        0.0
    } else {
        let mid = band_heights.len() / 2;
        if band_heights.len().is_multiple_of(2) {
            f64::from(band_heights[mid - 1] + band_heights[mid]) * 0.5
        } else {
            f64::from(band_heights[mid])
        }
    };

    // Collect horizontal ink runs per line along with per-column ink counts for valley splits.
    let mut line_runs: Vec<(usize, u32, u32, Vec<usize>)> = Vec::new();
    let mut run_widths: Vec<u32> = Vec::new();
    for (line_index, &(start_y, end_y)) in bands.iter().enumerate() {
        let mut col_ink = vec![0_usize; width as usize];
        for x in 0..width {
            let mut count = 0_usize;
            for y in start_y..=end_y {
                if working.get_pixel(x, y).0[0] < SCAN_INK_LUMA {
                    count += 1;
                }
            }
            col_ink[x as usize] = count;
        }
        let mut current_run: Option<(u32, u32)> = None;
        for (x_idx, &ink) in col_ink.iter().enumerate() {
            let x = x_idx as u32;
            if ink > 0 {
                match current_run {
                    Some((start, last)) if x == last + 1 => {
                        current_run = Some((start, x));
                    }
                    Some((start, last)) => {
                        let w = last - start + 1;
                        if w >= MIN_GLYPH_RUN_WIDTH_PX {
                            run_widths.push(w);
                            line_runs.push((
                                line_index,
                                start,
                                last,
                                col_ink[start as usize..=last as usize].to_vec(),
                            ));
                        }
                        current_run = Some((x, x));
                    }
                    None => {
                        current_run = Some((x, x));
                    }
                }
            }
        }
        if let Some((start, last)) = current_run {
            let w = last - start + 1;
            if w >= MIN_GLYPH_RUN_WIDTH_PX {
                run_widths.push(w);
                line_runs.push((
                    line_index,
                    start,
                    last,
                    col_ink[start as usize..=last as usize].to_vec(),
                ));
            }
        }
    }

    let single_cap = (median_scaled_h * 1.35).max(f64::from(MIN_GLYPH_RUN_WIDTH_PX));
    let mut normal_runs: Vec<u32> = run_widths
        .iter()
        .copied()
        .filter(|&w| f64::from(w) <= single_cap)
        .collect();
    normal_runs.sort_unstable();
    let typical_char_w = if !normal_runs.is_empty() {
        f64::from(normal_runs[normal_runs.len() / 2]).max(4.0)
    } else {
        (median_scaled_h * 0.68).max(4.0)
    };

    let tight_vertical_span = |x0: u32, x1: u32, band_y0: u32, band_y1: u32| -> (u32, u32) {
        let mut min_y = band_y1;
        let mut max_y = band_y0;
        let mut found = false;
        for y in band_y0..=band_y1 {
            for x in x0..=x1 {
                if working.get_pixel(x, y).0[0] < SCAN_INK_LUMA {
                    if !found {
                        min_y = y;
                        found = true;
                    }
                    max_y = y;
                    break;
                }
            }
        }
        if found {
            (min_y, max_y)
        } else {
            (band_y0, band_y1)
        }
    };

    let scale_x =
        |value: u32| -> u32 { ((f64::from(value) * width_scale).round() as u32).min(orig_width) };
    let scale_y =
        |value: u32| -> u32 { ((f64::from(value) * height_scale).round() as u32).min(orig_height) };

    let mut line_bottoms: Vec<Vec<u32>> = vec![Vec::new(); bands.len()];
    let mut char_boxes: Vec<SpecimenCharBox> = Vec::with_capacity(run_widths.len() + 8);
    for (line_index, start_x, end_x, col_ink) in line_runs {
        let (band_y0, band_y1) = bands[line_index];
        let run_w = end_x - start_x + 1;
        let pieces = if f64::from(run_w) > typical_char_w * 1.55 {
            ((f64::from(run_w) / typical_char_w).round() as usize).max(1)
        } else {
            1
        };

        let mut cuts = Vec::with_capacity(pieces + 1);
        cuts.push(0_u32);
        for split_idx in 1..pieces {
            let target = ((f64::from(run_w) * split_idx as f64) / pieces as f64).round() as u32;
            let search = ((f64::from(run_w) / pieces as f64) * 0.28).round().max(1.0) as u32;
            let prev_cut = *cuts.last().unwrap_or(&0) + 1;
            let lo = target.saturating_sub(search).max(prev_cut);
            let hi = (target + search).min(run_w.saturating_sub(1));
            let mut best = target.clamp(lo, hi.max(lo));
            let mut best_ink = usize::MAX;
            for offset in lo..=hi.max(lo) {
                let ink = col_ink.get(offset as usize).copied().unwrap_or(usize::MAX);
                if ink < best_ink {
                    best_ink = ink;
                    best = offset;
                }
            }
            cuts.push(best);
        }
        cuts.push(run_w);

        for window in cuts.windows(2) {
            let rel_x0 = window[0];
            let rel_x1 = window[1].saturating_sub(1).max(rel_x0);
            let bx0 = start_x + rel_x0;
            let bx1 = (start_x + rel_x1).min(end_x);
            let (by0, by1) = tight_vertical_span(bx0, bx1, band_y0, band_y1);
            line_bottoms[line_index].push(by1 + 1);
            let sx0 = scale_x(bx0);
            let sy0 = scale_y(by0);
            let sx1 = scale_x(bx1 + 1).max(sx0 + 1);
            let sy1 = scale_y(by1 + 1).max(sy0 + 1);
            char_boxes.push(SpecimenCharBox {
                rect_px: [sx0, sy0, sx1 - sx0, sy1 - sy0],
                line_index,
            });
        }
    }

    let lines: Vec<SpecimenLineBand> = bands
        .iter()
        .enumerate()
        .map(|(line_index, &(start_y, end_y))| {
            let bottoms = &mut line_bottoms[line_index];
            bottoms.sort_unstable();
            let baseline_scaled = if bottoms.is_empty() {
                end_y + 1
            } else {
                // Median box bottom sits cleanly on the typographic baseline even when
                // a line mixes lowercase ascenders, descenders, and punctuation.
                bottoms[bottoms.len() / 2]
            };
            let top_px = scale_y(start_y);
            let bottom_px = scale_y(end_y + 1).max(top_px + 1);
            let baseline_px = scale_y(baseline_scaled).clamp(top_px, bottom_px);
            SpecimenLineBand {
                top_px,
                bottom_px,
                baseline_px,
            }
        })
        .collect();

    let estimated_glyphs = char_boxes.len();
    let median_line_height_px = (median_scaled_h * height_scale).round() as u32;

    Ok(SpecimenScanSummary {
        image_width_px: orig_width,
        image_height_px: orig_height,
        detected_lines: lines.len(),
        estimated_glyphs,
        median_line_height_px,
        lines,
        char_boxes,
    })
}

fn is_ink_pixel(luma: u8, invert: bool) -> bool {
    if invert {
        luma > 255 - INK_LUMA_THRESHOLD
    } else {
        luma < INK_LUMA_THRESHOLD
    }
}

/// Tight pixel bounding box `(min_x, min_y, max_x_excl, max_y_excl)` of ink inside a region.
fn ink_bbox(gray: &image::GrayImage, rect: [u32; 4], invert: bool) -> Option<[u32; 4]> {
    let [rx, ry, rw, rh] = rect;
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0_u32;
    let mut max_y = 0_u32;
    for y in ry..ry.saturating_add(rh).min(gray.height()) {
        for x in rx..rx.saturating_add(rw).min(gray.width()) {
            if is_ink_pixel(gray.get_pixel(x, y).0[0], invert) {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x + 1);
                max_y = max_y.max(y + 1);
            }
        }
    }
    (min_x < max_x && min_y < max_y).then(|| [min_x, min_y, max_x - min_x, max_y - min_y])
}

/// Sub-pixel vertical bounds `(y_top, y_bot)` where row ink darkness crosses the 50% (`128.0`) iso-level.
///
/// Uses a robust per-row darkness rank (3rd-darkest pixel for crops at least 8 px wide) so
/// single-pixel dust speckles cannot skew bounds, while avoiding anti-aliased gray halo inflation.
fn subpixel_50pct_y_bounds(
    gray: &image::GrayImage,
    rect: [u32; 4],
    invert: bool,
) -> Option<(f64, f64)> {
    let [rx, ry, rw, rh] = rect;
    let x_end = rx.saturating_add(rw).min(gray.width());
    let y_end = ry.saturating_add(rh).min(gray.height());
    let width = x_end.saturating_sub(rx);
    let height = y_end.saturating_sub(ry);
    if width == 0 || height == 0 {
        return None;
    }

    let rank = if width >= 8 {
        2_usize
    } else if width >= 4 {
        1_usize
    } else {
        0_usize
    };

    let mut row_luma = Vec::with_capacity(height as usize);
    for y in ry..y_end {
        let mut darkest = [255_u8; 3];
        for x in rx..x_end {
            let raw = gray.get_pixel(x, y).0[0];
            let v = if invert { 255 - raw } else { raw };
            if v < darkest[0] {
                darkest[2] = darkest[1];
                darkest[1] = darkest[0];
                darkest[0] = v;
            } else if v < darkest[1] {
                darkest[2] = darkest[1];
                darkest[1] = v;
            } else if v < darkest[2] {
                darkest[2] = v;
            }
        }
        row_luma.push(f64::from(darkest[rank]));
    }

    let top_r = row_luma.iter().position(|&v| v <= 128.0);
    let bot_r = row_luma.iter().rposition(|&v| v <= 128.0);
    let (Some(top_r), Some(bot_r)) = (top_r, bot_r) else {
        let bbox = ink_bbox(gray, rect, invert)?;
        return Some((f64::from(bbox[1]), f64::from(bbox[1] + bbox[3])));
    };

    let y_top = if top_r > 0 {
        let v_above = row_luma[top_r - 1];
        let v_here = row_luma[top_r];
        let t = ((v_above - 128.0) / (v_above - v_here).max(1e-6)).clamp(0.0, 1.0);
        f64::from(ry) + (top_r as f64 - 0.5) + t
    } else {
        f64::from(ry)
    };
    let y_bot = if bot_r + 1 < row_luma.len() {
        let v_here = row_luma[bot_r];
        let v_below = row_luma[bot_r + 1];
        let t = ((128.0 - v_here) / (v_below - v_here).max(1e-6)).clamp(0.0, 1.0);
        f64::from(ry) + (bot_r as f64 + 0.5) + t
    } else {
        f64::from(y_end)
    };
    (y_bot > y_top + 1e-3).then_some((y_top, y_bot))
}

/// Sub-pixel horizontal bounds `(x_left, x_right)` where column ink darkness crosses the 50% (`128.0`) iso-level.
///
/// Uses a robust per-column darkness rank (3rd-darkest pixel for crops at least 8 px tall) so
/// single-pixel dust speckles cannot skew bounds, while avoiding anti-aliased gray halo inflation.
fn subpixel_50pct_x_bounds(
    gray: &image::GrayImage,
    rect: [u32; 4],
    invert: bool,
) -> Option<(f64, f64)> {
    let [rx, ry, rw, rh] = rect;
    let x_end = rx.saturating_add(rw).min(gray.width());
    let y_end = ry.saturating_add(rh).min(gray.height());
    let width = x_end.saturating_sub(rx);
    let height = y_end.saturating_sub(ry);
    if width == 0 || height == 0 {
        return None;
    }

    let rank = if height >= 8 {
        2_usize
    } else if height >= 4 {
        1_usize
    } else {
        0_usize
    };

    let mut col_luma = Vec::with_capacity(width as usize);
    for x in rx..x_end {
        let mut darkest = [255_u8; 3];
        for y in ry..y_end {
            let raw = gray.get_pixel(x, y).0[0];
            let v = if invert { 255 - raw } else { raw };
            if v < darkest[0] {
                darkest[2] = darkest[1];
                darkest[1] = darkest[0];
                darkest[0] = v;
            } else if v < darkest[1] {
                darkest[2] = darkest[1];
                darkest[1] = v;
            } else if v < darkest[2] {
                darkest[2] = v;
            }
        }
        col_luma.push(f64::from(darkest[rank]));
    }

    let left_c = col_luma.iter().position(|&v| v <= 128.0);
    let right_c = col_luma.iter().rposition(|&v| v <= 128.0);
    let (Some(left_c), Some(right_c)) = (left_c, right_c) else {
        let bbox = ink_bbox(gray, rect, invert)?;
        return Some((f64::from(bbox[0]), f64::from(bbox[0] + bbox[2])));
    };

    let x_left = if left_c > 0 {
        let v_before = col_luma[left_c - 1];
        let v_here = col_luma[left_c];
        let t = ((v_before - 128.0) / (v_before - v_here).max(1e-6)).clamp(0.0, 1.0);
        f64::from(rx) + (left_c as f64 - 0.5) + t
    } else {
        f64::from(rx)
    };
    let x_right = if right_c + 1 < col_luma.len() {
        let v_here = col_luma[right_c];
        let v_after = col_luma[right_c + 1];
        let t = ((128.0 - v_here) / (v_after - v_here).max(1e-6)).clamp(0.0, 1.0);
        f64::from(rx) + (right_c as f64 + 0.5) + t
    } else {
        f64::from(x_end)
    };
    (x_right > x_left + 1e-3).then_some((x_left, x_right))
}

/// Clamp `target_px_y` into `0.0..=f64::from(crop_h)` while carrying any out-of-crop vertical
/// baseline offset in `font_baseline_y` so raised glyphs and below-baseline crops retain exact
/// font-unit vertical placement.
fn calibrated_vertical_placement(target_px_y: f64, crop_h: u32, fupp: f64) -> (f64, f64) {
    let clamped_px_y = target_px_y.clamp(0.0, f64::from(crop_h));
    let font_baseline_y = (target_px_y - clamped_px_y) * fupp;
    (clamped_px_y, font_baseline_y)
}

/// Segment a horizontal strip into 3 glyph bounding boxes `[left, target, right]`.
fn segment_three_glyph_strip(
    gray: &image::GrayImage,
    invert: bool,
) -> Result<[[u32; 4]; 3], String> {
    let width = gray.width() as usize;
    let height = gray.height();
    let mut has_ink = vec![false; width];
    for (x, slot) in has_ink.iter_mut().enumerate() {
        let x_u32 = x as u32;
        for y in 0..height {
            if is_ink_pixel(gray.get_pixel(x_u32, y).0[0], invert) {
                *slot = true;
                break;
            }
        }
    }
    let mut runs: Vec<(u32, u32)> = Vec::new();
    let mut start: Option<u32> = None;
    for (x, &ink) in has_ink.iter().enumerate() {
        let x_u32 = x as u32;
        match (start, ink) {
            (None, true) => start = Some(x_u32),
            (Some(s), false) => {
                runs.push((s, x_u32));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        runs.push((s, width as u32));
    }
    if runs.len() < 3 {
        return Err(format!(
            "calibrated strip needs 3 separated glyphs ([left] [target] [right]), found {}",
            runs.len()
        ));
    }
    // Merge the closest adjacent runs until exactly 3 glyph clusters remain
    // (handles multi-part glyphs like `i`, `j`, `=`, or diacritics).
    while runs.len() > 3 {
        let mut best_gap = u32::MAX;
        let mut best_index = 0;
        for idx in 0..runs.len() - 1 {
            let gap = runs[idx + 1].0.saturating_sub(runs[idx].1);
            if gap < best_gap {
                best_gap = gap;
                best_index = idx;
            }
        }
        let merged = (runs[best_index].0, runs[best_index + 1].1);
        runs.splice(best_index..=best_index + 1, [merged]);
    }
    let mut boxes = [[0_u32; 4]; 3];
    for (slot, (x0, x1)) in boxes.iter_mut().zip(runs) {
        *slot = ink_bbox(gray, [x0, 0, x1 - x0, height], invert)
            .ok_or_else(|| "empty glyph cluster in strip".to_owned())?;
    }
    Ok(boxes)
}

/// Mask neighbor ink components that leak into `crop_px` from overlapping `sibling_boxes_px`.
fn mask_sibling_ink(
    gray: &image::GrayImage,
    crop_px: [u32; 4],
    sibling_boxes_px: &[[u32; 4]],
    invert: bool,
) -> Result<image::GrayImage, String> {
    use img2bez::image::imageops;

    let [cx, cy, cw, ch] = clamp_crop_rect(crop_px, gray.width(), gray.height())?;
    let mut sub = imageops::crop_imm(gray, cx, cy, cw, ch).to_image();
    if sibling_boxes_px.is_empty() {
        return Ok(sub);
    }

    let local_siblings: Vec<[u32; 4]> = sibling_boxes_px
        .iter()
        .filter_map(|&[sx, sy, sw, sh]| {
            let x0 = sx.max(cx);
            let y0 = sy.max(cy);
            let x1 = sx.saturating_add(sw).min(cx + cw);
            let y1 = sy.saturating_add(sh).min(cy + ch);
            (x0 < x1 && y0 < y1).then(|| [x0 - cx, y0 - cy, x1 - x0, y1 - y0])
        })
        .collect();
    if local_siblings.is_empty() {
        return Ok(sub);
    }

    let w = cw as usize;
    let h = ch as usize;
    let mut visited = vec![false; w * h];
    let mut components: Vec<Vec<(u32, u32)>> = Vec::new();
    let mut stack: Vec<(u32, u32)> = Vec::new();

    for y in 0..ch {
        for x in 0..cw {
            let idx = y as usize * w + x as usize;
            if visited[idx] || !is_ink_pixel(sub.get_pixel(x, y).0[0], invert) {
                continue;
            }
            visited[idx] = true;
            stack.push((x, y));
            let mut comp = Vec::new();
            while let Some((px, py)) = stack.pop() {
                comp.push((px, py));
                let x_lo = px.saturating_sub(1);
                let x_hi = (px + 1).min(cw - 1);
                let y_lo = py.saturating_sub(1);
                let y_hi = (py + 1).min(ch - 1);
                for ny in y_lo..=y_hi {
                    for nx in x_lo..=x_hi {
                        let nidx = ny as usize * w + nx as usize;
                        if !visited[nidx] && is_ink_pixel(sub.get_pixel(nx, ny).0[0], invert) {
                            visited[nidx] = true;
                            stack.push((nx, ny));
                        }
                    }
                }
            }
            components.push(comp);
        }
    }

    if components.is_empty() {
        return Ok(sub);
    }

    let in_rect =
        |x: u32, y: u32, r: [u32; 4]| x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3];
    let in_rect_f64 = |x: f64, y: f64, r: [u32; 4]| {
        x >= f64::from(r[0])
            && x <= f64::from(r[0] + r[2])
            && y >= f64::from(r[1])
            && y <= f64::from(r[1] + r[3])
    };
    let core_x0 = f64::from(cw) * 0.18;
    let core_x1 = f64::from(cw) * 0.82;
    let core_y0 = f64::from(ch) * 0.18;
    let core_y1 = f64::from(ch) * 0.82;

    // Find the primary target component: largest component with substantial non-sibling ink.
    let mut primary_idx: Option<usize> = None;
    let mut best_interior_pixels = 0_usize;
    for (idx, comp) in components.iter().enumerate() {
        let interior = comp
            .iter()
            .filter(|&&(x, y)| !local_siblings.iter().any(|&r| in_rect(x, y, r)))
            .count();
        if interior > best_interior_pixels {
            best_interior_pixels = interior;
            primary_idx = Some(idx);
        }
    }

    let bg = if invert { 0_u8 } else { 255_u8 };
    let mut wiped_mask = vec![false; w * h];
    let mut kept_mask = vec![false; w * h];

    for (idx, comp) in components.iter().enumerate() {
        let size = comp.len() as f64;
        let max_in_one_sibling = local_siblings
            .iter()
            .map(|&r| comp.iter().filter(|&&(x, y)| in_rect(x, y, r)).count())
            .max()
            .unwrap_or(0) as f64;
        let outside_all_siblings = comp
            .iter()
            .filter(|&&(x, y)| !local_siblings.iter().any(|&r| in_rect(x, y, r)))
            .count() as f64;
        let mean_x = comp.iter().map(|&(x, _)| f64::from(x)).sum::<f64>() / size;
        let mean_y = comp.iter().map(|&(_, y)| f64::from(y)).sum::<f64>() / size;
        let centroid_in_sibling = local_siblings
            .iter()
            .any(|&r| in_rect_f64(mean_x, mean_y, r));
        let centroid_in_core =
            mean_x >= core_x0 && mean_x <= core_x1 && mean_y >= core_y0 && mean_y <= core_y1;

        let is_leaked_sibling = primary_idx != Some(idx)
            && ((max_in_one_sibling / size > 0.60 && outside_all_siblings / size < 0.40)
                || (primary_idx.is_some() && centroid_in_sibling && !centroid_in_core));

        for &(x, y) in comp {
            let p_idx = y as usize * w + x as usize;
            if is_leaked_sibling {
                wiped_mask[p_idx] = true;
                sub.put_pixel(x, y, image::Luma([bg]));
            } else {
                kept_mask[p_idx] = true;
            }
        }
    }

    // Clear 1px anti-aliased fringe around wiped sibling pixels so soft halos do not trace.
    for y in 0..ch {
        for x in 0..cw {
            let p_idx = y as usize * w + x as usize;
            if wiped_mask[p_idx] || kept_mask[p_idx] {
                continue;
            }
            if !local_siblings.iter().any(|&r| in_rect(x, y, r)) {
                continue;
            }
            let mut touches_wiped = false;
            let mut touches_kept = false;
            let x_lo = x.saturating_sub(1);
            let x_hi = (x + 1).min(cw - 1);
            let y_lo = y.saturating_sub(1);
            let y_hi = (y + 1).min(ch - 1);
            for ny in y_lo..=y_hi {
                for nx in x_lo..=x_hi {
                    let nidx = ny as usize * w + nx as usize;
                    touches_wiped |= wiped_mask[nidx];
                    touches_kept |= kept_mask[nidx];
                }
            }
            if touches_wiped && !touches_kept {
                sub.put_pixel(x, y, image::Luma([bg]));
            }
        }
    }

    Ok(sub)
}

/// Upscale low-resolution crops and apply antisymmetric unsharp valley deconvolution.
///
/// Straight outer edges remain neutral (`l ≈ b`, `delta ≈ 0`), while narrow ink-bled notches
/// and counter valleys (`|l - b|` large) are boosted back across the Otsu threshold.
/// Returns the processed image alongside the applied integer upscale factor (`1..=4`).
fn recover_ink_bled_valleys(
    mut sub: image::GrayImage,
    calibration: &mut TraceCalibration,
) -> (image::GrayImage, u32) {
    use img2bez::image::imageops;

    let (cw, ch) = sub.dimensions();
    let max_edge = cw.max(ch);
    let mut scale = 1_u32;
    if max_edge > 0 && max_edge < 384 {
        let desired = (384 / max_edge).clamp(2, 4);
        for candidate in (2..=desired).rev() {
            let nw = cw.saturating_mul(candidate);
            let nh = ch.saturating_mul(candidate);
            if nw <= MAX_TRACE_IMAGE_EDGE
                && nh <= MAX_TRACE_IMAGE_EDGE
                && u64::from(nw) * u64::from(nh) <= MAX_TRACE_IMAGE_PIXELS
            {
                scale = candidate;
                break;
            }
        }
    }

    if scale > 1 {
        sub = imageops::resize(
            &sub,
            cw * scale,
            ch * scale,
            imageops::FilterType::CatmullRom,
        );
        calibration.font_units_per_pixel /= f64::from(scale);
        calibration.pixel_baseline_y *= f64::from(scale);
    }

    let sigma = 1.8 * scale as f32;
    let blurred = imageops::blur(&sub, sigma);
    let (w, h) = sub.dimensions();
    let mut out = image::GrayImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let l = f32::from(sub.get_pixel(x, y).0[0]);
            let b = f32::from(blurred.get_pixel(x, y).0[0]);
            let delta = l - b;
            let restored = if delta.abs() > 6.0 {
                let adj = delta - delta.signum() * 6.0;
                (l + 1.65 * adj).clamp(0.0, 255.0)
            } else {
                l
            };
            out.put_pixel(x, y, image::Luma([restored.round() as u8]));
        }
    }
    (out, scale)
}

/// One cubic segment in a closed contour ring.
#[derive(Clone, Copy, Debug)]
struct CubicSeg {
    p0: kurbo::Point,
    h1: kurbo::Point,
    h2: kurbo::Point,
    p3: kurbo::Point,
    start_smooth: bool,
    is_line: bool,
}

fn contour_to_cubic_ring(contour: &DrawingContour) -> Option<Vec<CubicSeg>> {
    use kurbo::{Point, QuadBez};

    let pts = &contour.points;
    if pts.len() < 2 || pts[0].kind == DrawingPointType::Move {
        return None;
    }
    let first_on = pts
        .iter()
        .position(|p| p.kind != DrawingPointType::Offcurve)?;
    let n = pts.len();
    let mut on_indices = Vec::new();
    for offset in 0..n {
        let idx = (first_on + offset) % n;
        if pts[idx].kind != DrawingPointType::Offcurve {
            on_indices.push(idx);
        }
    }
    if on_indices.len() < 2 {
        return None;
    }

    let mut segs = Vec::with_capacity(on_indices.len());
    for pos in 0..on_indices.len() {
        let start_idx = on_indices[pos];
        let end_idx = on_indices[(pos + 1) % on_indices.len()];
        let start_pt = &pts[start_idx];
        let end_pt = &pts[end_idx];
        let p0 = Point::new(start_pt.x, start_pt.y);
        let p3 = Point::new(end_pt.x, end_pt.y);

        let mut offs = Vec::new();
        let mut cur = (start_idx + 1) % n;
        while cur != end_idx {
            offs.push(Point::new(pts[cur].x, pts[cur].y));
            cur = (cur + 1) % n;
        }

        match offs.len() {
            0 => segs.push(CubicSeg {
                p0,
                h1: p0.lerp(p3, 1.0 / 3.0),
                h2: p0.lerp(p3, 2.0 / 3.0),
                p3,
                start_smooth: start_pt.smooth,
                is_line: true,
            }),
            1 => {
                let raised = QuadBez::new(p0, offs[0], p3).raise();
                segs.push(CubicSeg {
                    p0: raised.p0,
                    h1: raised.p1,
                    h2: raised.p2,
                    p3: raised.p3,
                    start_smooth: start_pt.smooth,
                    is_line: false,
                });
            }
            2 => segs.push(CubicSeg {
                p0,
                h1: offs[0],
                h2: offs[1],
                p3,
                start_smooth: start_pt.smooth,
                is_line: false,
            }),
            _ => {
                // Implied on-curve midpoints between consecutive quadratic off-curves.
                let mut cur_start = p0;
                let mut cur_smooth = start_pt.smooth;
                for i in 0..offs.len() {
                    let cur_end = if i + 1 == offs.len() {
                        p3
                    } else {
                        offs[i].midpoint(offs[i + 1])
                    };
                    let raised = QuadBez::new(cur_start, offs[i], cur_end).raise();
                    segs.push(CubicSeg {
                        p0: raised.p0,
                        h1: raised.p1,
                        h2: raised.p2,
                        p3: raised.p3,
                        start_smooth: cur_smooth,
                        is_line: false,
                    });
                    cur_start = cur_end;
                    cur_smooth = true;
                }
            }
        }
    }
    (!segs.is_empty()).then_some(segs)
}

fn incoming_tangent(seg: &CubicSeg) -> kurbo::Vec2 {
    let d = seg.p3 - seg.h2;
    if d.hypot() > 1e-6 {
        return d;
    }
    let d = seg.p3 - seg.h1;
    if d.hypot() > 1e-6 {
        return d;
    }
    seg.p3 - seg.p0
}

fn outgoing_tangent(seg: &CubicSeg) -> kurbo::Vec2 {
    let d = seg.h1 - seg.p0;
    if d.hypot() > 1e-6 {
        return d;
    }
    let d = seg.h2 - seg.p0;
    if d.hypot() > 1e-6 {
        return d;
    }
    seg.p3 - seg.p0
}

fn angle_between_deg(a: kurbo::Vec2, b: kurbo::Vec2) -> f64 {
    let la = a.hypot();
    let lb = b.hypot();
    if la < 1e-9 || lb < 1e-9 {
        return 0.0;
    }
    let cos = (a.dot(b) / (la * lb)).clamp(-1.0, 1.0);
    cos.acos().to_degrees()
}

fn is_local_x_extremum(p_prev: kurbo::Point, p: kurbo::Point, p_next: kurbo::Point) -> bool {
    (p.x < p_prev.x && p.x < p_next.x) || (p.x > p_prev.x && p.x > p_next.x)
}

fn is_local_y_extremum(p_prev: kurbo::Point, p: kurbo::Point, p_next: kurbo::Point) -> bool {
    (p.y < p_prev.y && p.y < p_next.y) || (p.y > p_prev.y && p.y > p_next.y)
}

/// Fit one cubic `[p0, p0 + alpha * t0, p3 + beta * t1, p3]` matching two adjacent cubics
/// while preserving endpoint tangent directions at `p0` and `p3`.
fn fit_merged_cubic(s1: &CubicSeg, s2: &CubicSeg) -> Option<(CubicSeg, f64)> {
    use kurbo::{CubicBez, ParamCurve as _, ParamCurveNearest as _};

    let p0 = s1.p0;
    let p3 = s2.p3;
    let v0 = outgoing_tangent(s1);
    let v1 = s2.h2 - p3;
    let l0 = v0.hypot();
    let l1 = v1.hypot();
    if l0 < 1e-6 || l1 < 1e-6 {
        return None;
    }
    let t0 = v0 / l0;
    let t1 = v1 / l1;

    let c1 = CubicBez::new(s1.p0, s1.h1, s1.h2, s1.p3);
    let c2 = CubicBez::new(s2.p0, s2.h1, s2.h2, s2.p3);
    let len1 = (s1.p0.distance(s1.h1) + s1.h1.distance(s1.h2) + s1.h2.distance(s1.p3)).max(1.0);
    let len2 = (s2.p0.distance(s2.h1) + s2.h1.distance(s2.h2) + s2.h2.distance(s2.p3)).max(1.0);
    let total_len = len1 + len2;
    let split = (len1 / total_len).clamp(0.15, 0.85);

    // Sample 9 interior points across both segments with arc-length parameter estimates.
    let mut samples = Vec::with_capacity(9);
    for k in 1..=4 {
        let f = f64::from(k) / 4.0;
        samples.push((split * f, c1.eval(f)));
    }
    for k in 1..=4 {
        let f = f64::from(k) / 5.0;
        samples.push((split + (1.0 - split) * f, c2.eval(f)));
    }
    // Include one extra sample near the first quarter of c1.
    samples.push((split * 0.125, c1.eval(0.125)));

    // Least-squares solve for scalar handle lengths (alpha, beta):
    // C(u) - B0(u) = (3 (1-u)^2 u) t0 * alpha + (3 (1-u) u^2) t1 * beta.
    let (mut a00, mut a01, mut a11, mut rhs0, mut rhs1) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for &(u, q) in &samples {
        let v = 1.0 - u;
        let b0 = v * v * v + 3.0 * v * v * u;
        let b3 = 3.0 * v * u * u + u * u * u;
        let base = kurbo::Point::new(b0 * p0.x + b3 * p3.x, b0 * p0.y + b3 * p3.y);
        let diff = q - base;
        let w1 = 3.0 * v * v * u;
        let w2 = 3.0 * v * u * u;
        let e1 = t0 * w1;
        let e2 = t1 * w2;
        a00 += e1.dot(e1);
        a01 += e1.dot(e2);
        a11 += e2.dot(e2);
        rhs0 += e1.dot(diff);
        rhs1 += e2.dot(diff);
    }
    let det = a00 * a11 - a01 * a01;
    let chord_third = (p0.distance(p3) / 3.0).max(1.0);
    let max_handle = 0.88 * total_len;
    let (alpha, beta) = if det.abs() >= 1e-9 {
        let a = (a11 * rhs0 - a01 * rhs1) / det;
        let b = (a00 * rhs1 - a01 * rhs0) / det;
        if a.is_finite()
            && b.is_finite()
            && a > 0.5
            && b > 0.5
            && a <= max_handle
            && b <= max_handle
        {
            (a, b)
        } else if angle_between_deg(t0, -t1) < 10.0 && chord_third <= max_handle {
            (chord_third, chord_third)
        } else {
            return None;
        }
    } else if angle_between_deg(t0, -t1) < 10.0 && chord_third <= max_handle {
        (chord_third, chord_third)
    } else {
        return None;
    };

    let h1_init = p0 + t0 * alpha;
    let h2_init = p3 + t1 * beta;
    let is_bunched_leg = s1.p0.distance(s1.p3) < 16.0 || s2.p0.distance(s2.p3) < 16.0;
    let chord = p0.distance(p3);
    let min_h = if !is_bunched_leg && chord >= 55.0 {
        (0.12 * chord).max(6.0)
    } else {
        1.0
    };

    // Build a 17-point reference polyline along (c1, c2) so inflection merges (where t0 || -t1)
    // can refine (alpha, beta) against geometric curve distance rather than fixed-u parameter error.
    let mut src_poly = [kurbo::Point::ZERO; 17];
    for k in 0..=8_u8 {
        src_poly[usize::from(k)] = c1.eval(f64::from(k) / 8.0);
    }
    for k in 1..=8_u8 {
        src_poly[8 + usize::from(k)] = c2.eval(f64::from(k) / 8.0);
    }
    let eval_ab = |al: f64, be: f64| -> f64 {
        if al < min_h || be < min_h || al > max_handle || be > max_handle {
            return f64::INFINITY;
        }
        if !is_bunched_leg && chord >= 55.0 && al.max(be) > 3.5 * al.min(be).max(1e-6) {
            return f64::INFINITY;
        }
        let cand = CubicBez::new(p0, p0 + t0 * al, p3 + t1 * be, p3);
        let mut cand_poly = [kurbo::Point::ZERO; 15];
        for (k, slot) in cand_poly.iter_mut().enumerate() {
            *slot = cand.eval(k as f64 / 14.0);
        }
        let mut err = 0.0_f64;
        for &pt in &src_poly[1..16] {
            err = err.max(point_to_polyline_dist(pt, &cand_poly, false));
        }
        for &pt in &cand_poly[1..14] {
            err = err.max(point_to_polyline_dist(pt, &src_poly, false));
        }
        err
    };

    let mut best_a = alpha.clamp(min_h, max_handle.max(min_h));
    let mut best_b = beta.clamp(min_h, max_handle.max(min_h));
    let mut best_err = eval_ab(best_a, best_b);
    let _ = (h1_init, h2_init);
    for &step in &[14.0_f64, 5.0, 1.5] {
        for _ in 0..3 {
            let mut improved = false;
            let (ba, bb) = (best_a, best_b);
            for &(da, db) in &[
                (step, 0.0),
                (-step, 0.0),
                (0.0, step),
                (0.0, -step),
                (step, step),
                (-step, -step),
                (step, -step),
                (-step, step),
            ] {
                let ca = (ba + da).clamp(min_h, max_handle.max(min_h));
                let cb = (bb + db).clamp(min_h, max_handle.max(min_h));
                let e = eval_ab(ca, cb);
                if e + 1e-4 < best_err {
                    best_a = ca;
                    best_b = cb;
                    best_err = e;
                    improved = true;
                }
            }
            if !improved {
                break;
            }
        }
    }
    if !best_err.is_finite() {
        return None;
    }

    let h1 = p0 + t0 * best_a;
    let h2 = p3 + t1 * best_b;
    let candidate = CubicBez::new(p0, h1, h2, p3);

    // Measure bidirectional max sampled distance across 9 samples.
    let mut max_err = 0.0_f64;
    for k in 1..=9 {
        let t = f64::from(k) / 10.0;
        let pt_src = if t <= split {
            c1.eval((t / split).clamp(0.0, 1.0))
        } else {
            c2.eval(((t - split) / (1.0 - split)).clamp(0.0, 1.0))
        };
        let d1 = candidate.nearest(pt_src, 1e-3).distance_sq.sqrt();
        max_err = max_err.max(d1);

        let pt_cand = candidate.eval(t);
        let d2 = c1
            .nearest(pt_cand, 1e-3)
            .distance_sq
            .min(c2.nearest(pt_cand, 1e-3).distance_sq)
            .sqrt();
        max_err = max_err.max(d2);
    }

    Some((
        CubicSeg {
            p0,
            h1,
            h2,
            p3,
            start_smooth: s1.start_smooth,
            is_line: false,
        },
        max_err,
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExtremumLock {
    None,
    VerticalX,
    HorizontalY,
}

/// Classify whether a smooth node `p` should lock its tangent to exact vertical (`VerticalX`) or
/// horizontal (`HorizontalY`).
///
/// Rejects bogus H/V locks on inner concave L-crotches (`H` stem-to-crossbar junctions) and
/// diagonal hairpin valley tips (`u` cut-in notch apex, `a` upper aperture pocket) where locking
/// horizontal or vertical would force a retrograde handle hook across the stroke or counter.
fn classify_smooth_hv_extremum(
    p_prev: kurbo::Point,
    p: kurbo::Point,
    p_next: kurbo::Point,
    d_in: kurbo::Vec2,
    d_out: kurbo::Vec2,
) -> ExtremumLock {
    let l_in = d_in.hypot();
    let l_out = d_out.hypot();
    if l_in < 1e-6 || l_out < 1e-6 {
        return ExtremumLock::None;
    }
    let avg = d_in / l_in + d_out / l_out;
    let dir = if avg.hypot() > 1e-9 {
        avg / avg.hypot()
    } else {
        d_out / l_out
    };

    let c_in = p - p_prev;
    let c_out = p_next - p;

    // 1. Long plumb vertical stem wall or flat horizontal bar wall transitioning monotonically
    //    into a bowl, arch, or serif curve (e.g. `u` inner counter wall, `H` outer stem fillet).
    let max_stem_tan = 40.0_f64.to_radians().tan();
    let in_is_plumb_v = c_in.y.abs() >= 135.0 && c_in.x.abs() <= 0.045 * c_in.y.abs();
    let out_is_plumb_v = c_out.y.abs() >= 135.0 && c_out.x.abs() <= 0.045 * c_out.y.abs();
    if dir.x.abs() <= dir.y.abs() * max_stem_tan
        && ((in_is_plumb_v
            && c_out.y * c_in.y >= 10.0 * c_in.y.abs()
            && c_out.y.abs() >= 0.22 * c_out.x.abs())
            || (out_is_plumb_v
                && c_in.y * c_out.y >= 10.0 * c_out.y.abs()
                && c_in.y.abs() >= 0.22 * c_in.x.abs()))
    {
        return ExtremumLock::VerticalX;
    }
    let in_is_flat_h = c_in.x.abs() >= 135.0 && c_in.y.abs() <= 0.045 * c_in.x.abs();
    let out_is_flat_h = c_out.x.abs() >= 135.0 && c_out.y.abs() <= 0.045 * c_out.x.abs();
    if dir.y.abs() <= dir.x.abs() * max_stem_tan
        && ((in_is_flat_h
            && c_out.x * c_in.x >= 10.0 * c_in.x.abs()
            && c_out.x.abs() >= 0.22 * c_out.y.abs())
            || (out_is_flat_h
                && c_in.x * c_out.x >= 10.0 * c_out.x.abs()
                && c_in.x.abs() >= 0.22 * c_in.y.abs()))
    {
        return ExtremumLock::HorizontalY;
    }

    // 2. True smooth local X/Y extremum or near-axis tangent (`<= 8°`), requiring monotonic
    //    travel along the locked tangent axis on both sides, natural tangent within `40°`, and
    //    neither adjacent chord being a steep perpendicular wall (`>= 16 u` at `> 76.5°`).
    let loc_x = is_local_x_extremum(p_prev, p, p_next);
    let loc_y = is_local_y_extremum(p_prev, p, p_next);
    let hv_tol_tan = 8.0_f64.to_radians().tan();
    let max_lock_tan = 40.0_f64.to_radians().tan();
    let near_v = dir.x.abs() <= dir.y.abs() * hv_tol_tan;
    let near_h = dir.y.abs() <= dir.x.abs() * hv_tol_tan;

    let sign_y = if dir.y.abs() >= 1e-6 {
        dir.y.signum()
    } else if (c_in.y + c_out.y) >= 0.0 {
        1.0
    } else {
        -1.0
    };
    let sign_x = if dir.x.abs() >= 1e-6 {
        dir.x.signum()
    } else if (c_in.x + c_out.x) >= 0.0 {
        1.0
    } else {
        -1.0
    };

    let c_in_len = c_in.hypot();
    let c_out_len = c_out.hypot();
    let can_v = (loc_x || near_v)
        && c_in.y * sign_y > 0.0
        && c_out.y * sign_y > 0.0
        && (c_in.y.abs() >= 4.0 || near_v)
        && (c_out.y.abs() >= 4.0 || near_v)
        && (c_in.y.abs() >= 0.24 * c_in.x.abs() || c_in_len < 16.0)
        && (c_out.y.abs() >= 0.24 * c_out.x.abs() || c_out_len < 16.0)
        && dir.x.abs() <= dir.y.abs() * max_lock_tan;

    let can_h = (loc_y || near_h)
        && c_in.x * sign_x > 0.0
        && c_out.x * sign_x > 0.0
        && (c_in.x.abs() >= 4.0 || near_h)
        && (c_out.x.abs() >= 4.0 || near_h)
        && (c_in.x.abs() >= 0.24 * c_in.y.abs() || c_in_len < 16.0)
        && (c_out.x.abs() >= 0.24 * c_out.y.abs() || c_out_len < 16.0)
        && dir.y.abs() <= dir.x.abs() * max_lock_tan;

    match (can_v, can_h) {
        (true, true) => {
            if dir.x.abs() <= dir.y.abs() {
                ExtremumLock::VerticalX
            } else {
                ExtremumLock::HorizontalY
            }
        }
        (true, false) => ExtremumLock::VerticalX,
        (false, true) => ExtremumLock::HorizontalY,
        (false, false) => ExtremumLock::None,
    }
}

fn quantize_scalar(value: f64, step: f64) -> f64 {
    (value / step).round() * step
}

fn quantize_point(p: kurbo::Point, step: f64) -> kurbo::Point {
    kurbo::Point::new(quantize_scalar(p.x, step), quantize_scalar(p.y, step))
}

/// Apply `Organic` / `Balanced` corner-filleting on straight `LineTo` polygon edges followed by
/// `img2bez`'s exact `smoothify` tangent alignment.
///
/// Curved contours from photographic/specimen scans (`!is_line`) pass straight through to
/// `img2bez`'s `smoothify` formula untouched, while synthetic sharp-corner straight lines round
/// cleanly inside their ink bounding box instead of bowing outward.
fn prepare_mode_topology(contours: &mut [DrawingContour], quality: TraceQualityOptions) {
    use kurbo::{CubicBez, ParamCurve as _, ParamCurveArclen as _};

    if !matches!(
        quality.mode,
        TraceModeChoice::Organic | TraceModeChoice::Balanced
    ) {
        return;
    }
    let keep_corner_deg = quality.smooth_keep_corner_deg.clamp(15.0, 180.0);
    let cos_threshold = keep_corner_deg.to_radians().cos();

    for contour in contours.iter_mut() {
        let Some(mut segs) = contour_to_cubic_ring(contour) else {
            continue;
        };
        if segs.len() < 2 {
            continue;
        }

        // 1. Confine sharp turns adjacent to straight `LineTo` edges into a compact corner arc
        //    so `smoothify` never rotates a 100+ u straight-line handle by 45 degrees.
        if segs.len() >= 3 {
            let mut idx = 0;
            while idx < segs.len() {
                let cur_len = segs.len();
                let prev = (idx + cur_len - 1) % cur_len;
                let seg_a = segs[prev];
                let seg_b = segs[idx];
                let turn = angle_between_deg(incoming_tangent(&seg_a), outgoing_tangent(&seg_b));
                let is_nearly_straight = |s: &CubicSeg| -> bool {
                    if s.is_line {
                        return true;
                    }
                    let chord = s.p3 - s.p0;
                    angle_between_deg(outgoing_tangent(s), chord) <= 18.0
                        && angle_between_deg(incoming_tangent(s), chord) <= 18.0
                };
                if !seg_b.start_smooth
                    && turn >= 15.0
                    && turn <= keep_corner_deg
                    && (is_nearly_straight(&seg_a) || is_nearly_straight(&seg_b))
                {
                    let bez_a = CubicBez::new(seg_a.p0, seg_a.h1, seg_a.h2, seg_a.p3);
                    let bez_b = CubicBez::new(seg_b.p0, seg_b.h1, seg_b.h2, seg_b.p3);
                    let arc_a = bez_a.arclen(0.25);
                    let arc_b = bez_b.arclen(0.25);
                    let r = 12.0_f64.min(0.24 * arc_a).min(0.24 * arc_b);
                    if r >= 11.0 {
                        let find_tail = |bez: CubicBez, target: f64| -> f64 {
                            let (mut lo, mut hi) = (0.50_f64, 0.99_f64);
                            for _ in 0..8 {
                                let mid = 0.5 * (lo + hi);
                                if bez.subsegment(mid..1.0).arclen(0.25) > target {
                                    lo = mid;
                                } else {
                                    hi = mid;
                                }
                            }
                            0.5 * (lo + hi)
                        };
                        let find_head = |bez: CubicBez, target: f64| -> f64 {
                            let (mut lo, mut hi) = (0.01_f64, 0.50_f64);
                            for _ in 0..8 {
                                let mid = 0.5 * (lo + hi);
                                if bez.subsegment(0.0..mid).arclen(0.25) < target {
                                    lo = mid;
                                } else {
                                    hi = mid;
                                }
                            }
                            0.5 * (lo + hi)
                        };
                        let left_a = bez_a.subsegment(0.0..find_tail(bez_a, r));
                        let right_b = bez_b.subsegment(find_head(bez_b, r)..1.0);
                        let p_a = left_a.p3;
                        let p_b = right_b.p0;
                        let fillet_chord = p_a.distance(p_b);
                        if fillet_chord >= 15.5
                            && left_a.p0.distance(p_a) >= 18.0
                            && p_b.distance(right_b.p3) >= 18.0
                        {
                            let va = left_a.p3 - left_a.p2;
                            let vb = right_b.p1 - right_b.p0;
                            let ua = if va.hypot() > 1e-6 {
                                va / va.hypot()
                            } else {
                                (p_a - left_a.p0) / left_a.p0.distance(p_a).max(1.0)
                            };
                            let ub = if vb.hypot() > 1e-6 {
                                vb / vb.hypot()
                            } else {
                                (right_b.p3 - p_b) / p_b.distance(right_b.p3).max(1.0)
                            };
                            let h_len = 0.55 * r;
                            segs[prev] = CubicSeg {
                                p0: left_a.p0,
                                h1: left_a.p1,
                                h2: left_a.p2,
                                p3: p_a,
                                start_smooth: seg_a.start_smooth,
                                is_line: false,
                            };
                            let fillet = CubicSeg {
                                p0: p_a,
                                h1: p_a + ua * h_len,
                                h2: p_b - ub * h_len,
                                p3: p_b,
                                start_smooth: true,
                                is_line: false,
                            };
                            segs[idx] = CubicSeg {
                                p0: p_b,
                                h1: right_b.p1,
                                h2: right_b.p2,
                                p3: right_b.p3,
                                start_smooth: true,
                                is_line: false,
                            };
                            segs.insert(idx, fillet);
                            idx += 2;
                            continue;
                        }
                    }
                }
                idx += 1;
            }
        }

        // 2. Apply `img2bez`'s exact `smoothify` tangent alignment at vertices within
        //    `keep_corner_deg`.
        let n = segs.len();
        for i in 0..n {
            let prev = (i + n - 1) % n;
            let p = segs[i].p0;
            let d_in = p - segs[prev].h2;
            let d_out = segs[i].h1 - p;
            let (lin, lout) = (d_in.hypot(), d_out.hypot());
            if lin < 1e-6 || lout < 1e-6 {
                continue;
            }
            let cos_turn = (d_in / lin).dot(d_out / lout);
            if cos_turn < cos_threshold {
                segs[i].start_smooth = false;
                continue;
            }
            let t = d_in / lin + d_out / lout;
            let tl = t.hypot();
            if tl < 1e-9 {
                continue;
            }
            let dir = t / tl;
            let scale = ((1.0 + cos_turn.clamp(-1.0, 1.0)) * 0.5).sqrt();
            let (cap_in, cap_out) = if cos_turn < 0.96 {
                let l_min = lin.min(lout);
                (lin.min(2.2 * l_min), lout.min(2.2 * l_min))
            } else {
                (lin, lout)
            };
            segs[prev].h2 = p - dir * (cap_in * scale);
            segs[i].h1 = p + dir * (cap_out * scale);
            segs[prev].is_line = false;
            segs[i].is_line = false;
            segs[i].start_smooth = true;
        }

        *contour = mixed_ring_to_contour(&segs);
    }
}

/// Insert missing on-curve X/Y extrema via lossless De Casteljau subdivision whenever a cubic
/// segment bows `>= 2.0 u` outside its endpoint box and both sub-chords stay `>= 16.0 u`.
fn insert_missing_hv_extrema(contours: &mut [DrawingContour]) {
    use kurbo::{CubicBez, ParamCurve as _, ParamCurveExtrema as _};

    for contour in contours.iter_mut() {
        let Some(mut segs) = contour_to_cubic_ring(contour) else {
            continue;
        };
        let max_segs = segs.len().saturating_mul(3).saturating_add(8);
        let mut idx = 0;
        while idx < segs.len() && segs.len() < max_segs {
            let seg = segs[idx];
            if seg.is_line {
                idx += 1;
                continue;
            }
            let bez = CubicBez::new(seg.p0, seg.h1, seg.h2, seg.p3);
            let min_x = seg.p0.x.min(seg.p3.x);
            let max_x = seg.p0.x.max(seg.p3.x);
            let min_y = seg.p0.y.min(seg.p3.y);
            let max_y = seg.p0.y.max(seg.p3.y);
            let split_t = bez.extrema().into_iter().find(|&t| {
                if !(0.06..=0.94).contains(&t) {
                    return false;
                }
                let pt = bez.eval(t);
                let protrudes = pt.x < min_x - 2.0
                    || pt.x > max_x + 2.0
                    || pt.y < min_y - 2.0
                    || pt.y > max_y + 2.0;
                protrudes && seg.p0.distance(pt) >= 16.0 && pt.distance(seg.p3) >= 16.0
            });
            if let Some(t) = split_t {
                let left = bez.subsegment(0.0..t);
                let right = bez.subsegment(t..1.0);
                segs[idx] = CubicSeg {
                    p0: left.p0,
                    h1: left.p1,
                    h2: left.p2,
                    p3: left.p3,
                    start_smooth: seg.start_smooth,
                    is_line: false,
                };
                segs.insert(
                    idx + 1,
                    CubicSeg {
                        p0: right.p0,
                        h1: right.p1,
                        h2: right.p2,
                        p3: right.p3,
                        start_smooth: true,
                        is_line: false,
                    },
                );
                continue;
            }
            idx += 1;
        }
        *contour = mixed_ring_to_contour(&segs);
    }
}

#[derive(Clone, Copy, Debug)]
struct VerticalAffine {
    min_y: f64,
    new_min_y: f64,
    scale_y: f64,
}

/// Uniformly register flat/multi-stem tops onto `target_x_height` or `target_cap_height` and
/// flat/multi-foot bases onto `y = 0.0` via a gentle whole-glyph vertical affine transform.
///
/// Because every on-curve and off-curve point scales/translates together (`0.90..=1.10`), curve
/// tangents, handle ratios, and organic fillets from `img2bez` remain 100% undistorted while
/// round-bowl optical overshoots (`o`, `O`, `S`, `C`, `0`) are preserved untouched.
fn register_contours_to_metric_bands(
    contours: &mut [DrawingContour],
    target_x_height: Option<f64>,
    target_cap_height: Option<f64>,
    is_font_garden: bool,
) -> ((Option<f64>, Option<f64>), Option<VerticalAffine>) {
    use kurbo::{CubicBez, ParamCurve as _};

    let mut samples: Vec<kurbo::Point> = Vec::new();
    for contour in contours.iter() {
        if let Some(segs) = contour_to_cubic_ring(contour) {
            for seg in &segs {
                if seg.is_line {
                    for step in 0..=32 {
                        samples.push(seg.p0.lerp(seg.p3, f64::from(step) / 32.0));
                    }
                } else {
                    let bez = CubicBez::new(seg.p0, seg.h1, seg.h2, seg.p3);
                    for step in 0..=64 {
                        samples.push(bez.eval(f64::from(step) / 64.0));
                    }
                }
            }
        }
    }
    if samples.is_empty() {
        return ((None, None), None);
    }

    let min_y = samples.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
    let max_y = samples
        .iter()
        .map(|p| p.y)
        .fold(f64::NEG_INFINITY, f64::max);
    let span_y = max_y - min_y;
    if !span_y.is_finite() || span_y < 32.0 {
        return ((None, None), None);
    }

    let band_x_span = |lo: f64, hi: f64| -> f64 {
        let mut x0 = f64::INFINITY;
        let mut x1 = f64::NEG_INFINITY;
        for p in &samples {
            if p.y >= lo && p.y <= hi {
                x0 = x0.min(p.x);
                x1 = x1.max(p.x);
            }
        }
        if x1 > x0 { x1 - x0 } else { 0.0 }
    };
    let has_disconnected_x_peaks = |lo: f64, hi: f64| -> bool {
        let mut xs: Vec<f64> = samples
            .iter()
            .filter(|p| p.y >= lo && p.y <= hi)
            .map(|p| p.x)
            .collect();
        if xs.len() < 2 {
            return false;
        }
        xs.sort_by(f64::total_cmp);
        xs.windows(2).any(|w| w[1] - w[0] >= 72.0)
    };
    let is_flat_or_multi_band = |s2: f64, multi: bool| -> bool { multi || s2 >= 120.0 };

    let top_target = [target_x_height, target_cap_height]
        .into_iter()
        .flatten()
        .filter(|v| v.is_finite() && (max_y - *v).abs() <= 36.0)
        .min_by(|a, b| (max_y - *a).abs().total_cmp(&(max_y - *b).abs()))
        .map(|v| {
            if is_font_garden {
                let s8 = quantize_scalar(v, 8.0);
                if (s8 - v).abs() <= 3.0 {
                    s8
                } else {
                    quantize_scalar(v, 2.0)
                }
            } else {
                v.round()
            }
        });

    let top_s2 = band_x_span(max_y - 2.0, max_y + 0.5);
    let top_multi = has_disconnected_x_peaks(max_y - 16.0, max_y + 0.5);
    let snap_top = top_target.is_some() && is_flat_or_multi_band(top_s2, top_multi);
    let new_max_y = if snap_top {
        top_target.expect("checked some")
    } else {
        max_y
    };

    let bot_s2 = band_x_span(min_y - 0.5, min_y + 3.0);
    let bot_multi = has_disconnected_x_peaks(min_y - 0.5, min_y + 16.0);
    let snap_bottom = (-4.5..=14.0).contains(&min_y)
        || ((-18.0..-4.5).contains(&min_y) && is_flat_or_multi_band(bot_s2, bot_multi));
    let new_min_y = if snap_bottom { 0.0 } else { min_y };

    if !snap_top && !snap_bottom {
        return ((None, None), None);
    }
    let new_span_y = new_max_y - new_min_y;
    let scale_y = new_span_y / span_y;
    if !(0.90..=1.10).contains(&scale_y) {
        return ((None, None), None);
    }
    for contour in contours.iter_mut() {
        for pt in &mut contour.points {
            pt.y = new_min_y + (pt.y - min_y) * scale_y;
        }
    }
    (
        (
            snap_bottom.then_some(new_min_y),
            snap_top.then_some(new_max_y),
        ),
        Some(VerticalAffine {
            min_y,
            new_min_y,
            scale_y,
        }),
    )
}

/// Finalize `img2bez` contours onto the active standard's coordinate grid (`2.0` on `Font.Garden`,
/// `1.0` on `Google Fonts`) while preserving `img2bez`'s exact node positions and raster-fitted
/// handle geometry (`<= 0.45°` G1 collinearity and exact H/V extremum alignment).
fn snap_contours_preserving_img2bez(
    contours: Vec<DrawingContour>,
    quality: TraceQualityOptions,
    metric_y_clamp: (Option<f64>, Option<f64>),
) -> Vec<DrawingContour> {
    use kurbo::Point;

    if !matches!(
        quality.mode,
        TraceModeChoice::Organic | TraceModeChoice::Balanced | TraceModeChoice::SmoothG2
    ) {
        return contours;
    }

    let is_font_garden = quality.standard == crate::font::standard::DesignStandard::FontGarden;
    let fine_step = if is_font_garden { 2.0 } else { 1.0 };
    let force_all_smooth = matches!(
        quality.mode,
        TraceModeChoice::Organic | TraceModeChoice::SmoothG2
    ) && quality.smooth_keep_corner_deg >= 179.5;
    let gcd_i32 = |mut a: i32, mut b: i32| -> i32 {
        a = a.abs();
        b = b.abs();
        while b != 0 {
            let t = a % b;
            a = b;
            b = t;
        }
        a
    };

    contours
        .into_iter()
        .map(|contour| {
            let Some(mut segs) = contour_to_cubic_ring(&contour) else {
                return contour;
            };
            if segs.len() < 2 {
                return contour;
            }

            // 1. Normalize smooth flags (`Organic` / `SmoothG2` at `180°` keeps all points smooth;
            //    `Balanced` preserves corners exceeding `smooth_keep_corner_deg`).
            let n0 = segs.len();
            for i in 0..n0 {
                if force_all_smooth {
                    segs[i].start_smooth = true;
                    segs[i].is_line = false;
                } else if segs[i].start_smooth {
                    let prev = (i + n0 - 1) % n0;
                    if segs[prev].is_line || segs[i].is_line {
                        segs[i].start_smooth = false;
                    } else {
                        let turn = angle_between_deg(
                            incoming_tangent(&segs[prev]),
                            outgoing_tangent(&segs[i]),
                        );
                        if turn > quality.smooth_keep_corner_deg {
                            segs[i].start_smooth = false;
                        }
                    }
                }
            }

            // 2. Snap on-curve points to `fine_step`, translating attached handles by the same
            //    sub-unit delta (`<= 1.0 u`) so `img2bez`'s local tangent directions stay intact.
            let n1 = segs.len();
            for i in 0..n1 {
                let prev = (i + n1 - 1) % n1;
                let old_p = segs[i].p0;
                let mut new_p = quantize_point(old_p, fine_step);
                if let Some(lo) = metric_y_clamp.0
                    && (new_p.y - lo).abs() <= fine_step
                {
                    new_p.y = lo;
                }
                if let Some(hi) = metric_y_clamp.1
                    && (new_p.y - hi).abs() <= fine_step
                {
                    new_p.y = hi;
                }
                let dp = new_p - old_p;
                segs[i].p0 = new_p;
                segs[prev].p3 = new_p;
                if !segs[i].is_line {
                    segs[i].h1 += dp;
                } else {
                    segs[i].h1 = segs[i].p0.lerp(segs[i].p3, 1.0 / 3.0);
                    segs[i].h2 = segs[i].p0.lerp(segs[i].p3, 2.0 / 3.0);
                }
                if !segs[prev].is_line {
                    segs[prev].h2 += dp;
                } else {
                    segs[prev].h1 = segs[prev].p0.lerp(segs[prev].p3, 1.0 / 3.0);
                    segs[prev].h2 = segs[prev].p0.lerp(segs[prev].p3, 2.0 / 3.0);
                }
            }

            // 3. Collapse only bunched smooth micro-chords (`< 15.2 u`) if grid rounding brought
            //    two adjacent smooth nodes closer than `audit_drawing_contours`'s 15 u threshold.
            while segs.len() > 3 {
                let len = segs.len();
                let mut merge_target: Option<(usize, CubicSeg)> = None;
                for curr in 0..len {
                    if !segs[curr].start_smooth {
                        continue;
                    }
                    let prev = (curr + len - 1) % len;
                    let next = (curr + 1) % len;
                    let bunched_prev =
                        segs[prev].start_smooth && segs[prev].p0.distance(segs[curr].p0) < 15.2;
                    let bunched_curr =
                        segs[next].start_smooth && segs[curr].p0.distance(segs[curr].p3) < 15.2;
                    if !bunched_prev && !bunched_curr {
                        continue;
                    }
                    let merged = fit_merged_cubic(&segs[prev], &segs[curr])
                        .map(|(m, _)| m)
                        .unwrap_or(CubicSeg {
                            p0: segs[prev].p0,
                            h1: segs[prev].h1,
                            h2: segs[curr].h2,
                            p3: segs[curr].p3,
                            start_smooth: segs[prev].start_smooth,
                            is_line: false,
                        });
                    merge_target = Some((curr, merged));
                    break;
                }
                let Some((curr, merged)) = merge_target else {
                    break;
                };
                let prev = (curr + len - 1) % len;
                if prev < curr {
                    segs[prev] = merged;
                    segs.remove(curr);
                } else {
                    segs[prev] = merged;
                    segs.remove(0);
                }
            }

            // 4. Quantize off-curve handles onto `fine_step` closest to `img2bez`'s exact handles
            //    while preserving G1 collinearity (`<= 0.45°`) and H/V extremum locks.
            let len = segs.len();
            let mut locks = vec![ExtremumLock::None; len];
            for i in 0..len {
                let prev = (i + len - 1) % len;
                let p = segs[i].p0;
                if !segs[i].start_smooth {
                    if !segs[prev].is_line {
                        segs[prev].h2 = quantize_point(segs[prev].h2, fine_step);
                    }
                    if !segs[i].is_line {
                        segs[i].h1 = quantize_point(segs[i].h1, fine_step);
                    }
                    continue;
                }
                segs[prev].is_line = false;
                segs[i].is_line = false;

                let d_in = incoming_tangent(&segs[prev]);
                let d_out = outgoing_tangent(&segs[i]);
                let lin = (p - segs[prev].h2).hypot().max(fine_step);
                let lout = (segs[i].h1 - p).hypot().max(fine_step);
                let u_in = if d_in.hypot() > 1e-6 {
                    d_in / d_in.hypot()
                } else {
                    kurbo::Vec2::new(1.0, 0.0)
                };
                let u_out = if d_out.hypot() > 1e-6 {
                    d_out / d_out.hypot()
                } else {
                    u_in
                };
                let sum = u_in + u_out;
                let dir = if sum.hypot() > 1e-6 {
                    sum / sum.hypot()
                } else {
                    u_out
                };
                let orig_in = p - dir * lin;
                let orig_out = p + dir * lout;

                let p_prev = segs[prev].p0;
                let p_next = segs[i].p3;
                let spans_x = (p_next.x - p_prev.x).abs() >= fine_step
                    && (p.x - p_prev.x) * (p_next.x - p.x) >= -1e-6;
                let on_snapped_top = metric_y_clamp.1.is_some_and(|hi| {
                    (p.y - hi).abs() < 1e-6 && spans_x && p.y >= p_prev.y && p.y >= p_next.y
                });
                let on_snapped_bot = metric_y_clamp.0.is_some_and(|lo| {
                    (p.y - lo).abs() < 1e-6 && spans_x && p.y <= p_prev.y && p.y <= p_next.y
                });
                let lock = if on_snapped_top || on_snapped_bot {
                    ExtremumLock::HorizontalY
                } else {
                    classify_smooth_hv_extremum(p_prev, p, p_next, p - orig_in, orig_out - p)
                };
                locks[i] = lock;

                let in_metric_y = |c: Point| -> bool {
                    metric_y_clamp.0.is_none_or(|lo| c.y >= lo - 0.01)
                        && metric_y_clamp.1.is_none_or(|hi| c.y <= hi + 0.01)
                };
                match lock {
                    ExtremumLock::VerticalX => {
                        let sign = if (p_next.y - p_prev.y).abs() >= 1.0 {
                            (p_next.y - p_prev.y).signum()
                        } else if dir.y >= 0.0 {
                            1.0
                        } else {
                            -1.0
                        };
                        let mut q_in = quantize_scalar(lin, fine_step).max(fine_step);
                        let mut q_out = quantize_scalar(lout, fine_step).max(fine_step);
                        if let Some(lo) = metric_y_clamp.0 {
                            if sign > 0.0 {
                                q_in = q_in.min((p.y - lo).max(fine_step));
                            } else {
                                q_out = q_out.min((p.y - lo).max(fine_step));
                            }
                        }
                        if let Some(hi) = metric_y_clamp.1 {
                            if sign > 0.0 {
                                q_out = q_out.min((hi - p.y).max(fine_step));
                            } else {
                                q_in = q_in.min((hi - p.y).max(fine_step));
                            }
                        }
                        segs[prev].h2 = Point::new(p.x, p.y - sign * q_in);
                        segs[i].h1 = Point::new(p.x, p.y + sign * q_out);
                    }
                    ExtremumLock::HorizontalY => {
                        let sign = if (p_next.x - p_prev.x).abs() >= 1.0 {
                            (p_next.x - p_prev.x).signum()
                        } else if dir.x >= 0.0 {
                            1.0
                        } else {
                            -1.0
                        };
                        let q_in = quantize_scalar(lin, fine_step).max(fine_step);
                        let q_out = quantize_scalar(lout, fine_step).max(fine_step);
                        segs[prev].h2 = Point::new(p.x - sign * q_in, p.y);
                        segs[i].h1 = Point::new(p.x + sign * q_out, p.y);
                    }
                    ExtremumLock::None => {
                        let search_grid = |grid_step: f64| -> Option<(Point, Point)> {
                            let q_in = quantize_point(orig_in, grid_step);
                            let q_out = quantize_point(orig_out, grid_step);
                            let mut best: Option<(Point, Point, f64)> = None;
                            for dx1 in -3..=3 {
                                for dy1 in -3..=3 {
                                    let c_in = Point::new(
                                        q_in.x + f64::from(dx1) * grid_step,
                                        q_in.y + f64::from(dy1) * grid_step,
                                    );
                                    if (p - c_in).hypot() < grid_step
                                        || (p - c_in).dot(dir) <= 0.0
                                        || !in_metric_y(c_in)
                                    {
                                        continue;
                                    }
                                    for dx2 in -3..=3 {
                                        for dy2 in -3..=3 {
                                            let c_out = Point::new(
                                                q_out.x + f64::from(dx2) * grid_step,
                                                q_out.y + f64::from(dy2) * grid_step,
                                            );
                                            if (c_out - p).hypot() < grid_step
                                                || (c_out - p).dot(dir) <= 0.0
                                                || !in_metric_y(c_out)
                                            {
                                                continue;
                                            }
                                            let a = angle_between_deg(p - c_in, c_out - p);
                                            if a > 0.45 {
                                                continue;
                                            }
                                            let disp =
                                                c_in.distance(orig_in) + c_out.distance(orig_out);
                                            let score = disp + a * 0.5;
                                            if best.is_none_or(|(_, _, bs)| score < bs) {
                                                best = Some((c_in, c_out, score));
                                            }
                                        }
                                    }
                                }
                            }
                            best.map(|(ci, co, _)| (ci, co))
                        };

                        let search_collinear_lattice = |grid_step: f64| -> Option<(Point, Point)> {
                            let mut best: Option<(Point, Point, f64)> = None;
                            for ux in -12_i32..=12 {
                                for uy in -12_i32..=12 {
                                    if (ux == 0 && uy == 0) || gcd_i32(ux, uy) != 1 {
                                        continue;
                                    }
                                    let sv = kurbo::Vec2::new(
                                        f64::from(ux) * grid_step,
                                        f64::from(uy) * grid_step,
                                    );
                                    if sv.dot(dir) <= 0.0 {
                                        continue;
                                    }
                                    let sv_len2 = sv.hypot2();
                                    let kin_f = (p - orig_in).dot(sv) / sv_len2;
                                    let kout_f = (orig_out - p).dot(sv) / sv_len2;
                                    let kin_lo = (kin_f.floor() as i32).max(1);
                                    let kin_hi = (kin_f.ceil() as i32).max(1);
                                    let kout_lo = (kout_f.floor() as i32).max(1);
                                    let kout_hi = (kout_f.ceil() as i32).max(1);
                                    for kin in kin_lo..=kin_hi {
                                        let c_in = p - sv * f64::from(kin);
                                        if !in_metric_y(c_in) {
                                            continue;
                                        }
                                        for kout in kout_lo..=kout_hi {
                                            let c_out = p + sv * f64::from(kout);
                                            if !in_metric_y(c_out) {
                                                continue;
                                            }
                                            let disp =
                                                c_in.distance(orig_in) + c_out.distance(orig_out);
                                            if disp <= 28.0
                                                && best.is_none_or(|(_, _, bs)| disp < bs)
                                            {
                                                best = Some((c_in, c_out, disp));
                                            }
                                        }
                                    }
                                }
                            }
                            best.map(|(ci, co, _)| (ci, co))
                        };

                        if let Some((ci, co)) = search_grid(fine_step) {
                            segs[prev].h2 = ci;
                            segs[i].h1 = co;
                        } else if let Some((ci, co)) = search_collinear_lattice(fine_step) {
                            segs[prev].h2 = ci;
                            segs[i].h1 = co;
                        } else if !is_font_garden
                            && quality.allow_off_grid_handles
                            && let Some((ci, co)) = search_grid(0.5)
                        {
                            segs[prev].h2 = ci;
                            segs[i].h1 = co;
                        } else {
                            let mid_v = 0.5 * ((p - orig_in) + (orig_out - p));
                            let mut iv = kurbo::Vec2::new(
                                quantize_scalar(mid_v.x, fine_step),
                                quantize_scalar(mid_v.y, fine_step),
                            );
                            if iv.hypot() < fine_step {
                                iv = if mid_v.x.abs() >= mid_v.y.abs() {
                                    kurbo::Vec2::new(
                                        if mid_v.x >= 0.0 {
                                            fine_step
                                        } else {
                                            -fine_step
                                        },
                                        0.0,
                                    )
                                } else {
                                    kurbo::Vec2::new(
                                        0.0,
                                        if mid_v.y >= 0.0 {
                                            fine_step
                                        } else {
                                            -fine_step
                                        },
                                    )
                                };
                            }
                            segs[prev].h2 = p - iv;
                            segs[i].h1 = p + iv;
                        }
                    }
                }
            }

            // 5. Post-quantization H/V lock consistency pass: if lattice rounding nudged an
            //    unlocked node's tangent inside `classify_smooth_hv_extremum`'s H/V cone, align
            //    its handles onto the H/V axis on `fine_step`.
            for i in 0..len {
                if !segs[i].start_smooth || locks[i] != ExtremumLock::None {
                    continue;
                }
                let prev = (i + len - 1) % len;
                let p = segs[i].p0;
                let d_in = incoming_tangent(&segs[prev]);
                let d_out = outgoing_tangent(&segs[i]);
                match classify_smooth_hv_extremum(segs[prev].p0, p, segs[i].p3, d_in, d_out) {
                    ExtremumLock::VerticalX => {
                        let sign_y = (segs[i].h1.y - segs[prev].h2.y).signum();
                        let sign = if sign_y == 0.0 { 1.0 } else { sign_y };
                        let q_in = quantize_scalar((p.y - segs[prev].h2.y).abs(), fine_step)
                            .max(fine_step);
                        let q_out =
                            quantize_scalar((segs[i].h1.y - p.y).abs(), fine_step).max(fine_step);
                        segs[prev].h2 = Point::new(p.x, p.y - sign * q_in);
                        segs[i].h1 = Point::new(p.x, p.y + sign * q_out);
                        locks[i] = ExtremumLock::VerticalX;
                    }
                    ExtremumLock::HorizontalY => {
                        let sign_x = (segs[i].h1.x - segs[prev].h2.x).signum();
                        let sign = if sign_x == 0.0 { 1.0 } else { sign_x };
                        let q_in = quantize_scalar((p.x - segs[prev].h2.x).abs(), fine_step)
                            .max(fine_step);
                        let q_out =
                            quantize_scalar((segs[i].h1.x - p.x).abs(), fine_step).max(fine_step);
                        segs[prev].h2 = Point::new(p.x - sign * q_in, p.y);
                        segs[i].h1 = Point::new(p.x + sign * q_out, p.y);
                        locks[i] = ExtremumLock::HorizontalY;
                    }
                    ExtremumLock::None => {}
                }
            }

            mixed_ring_to_contour(&segs)
        })
        .collect()
}

/// Bevel sharp outer corners (`turn >= 75°`, adjacent legs `>= 32 u`) with clean 45-degree
/// dyadic chamfers (`16 u` on `Font.Garden`, `14 u` on `Google Fonts`) quantized onto `step`.
fn apply_dyadic_chamfers(
    contours: Vec<DrawingContour>,
    step: f64,
    chamfer_size: f64,
) -> Vec<DrawingContour> {
    use kurbo::Point;

    contours
        .into_iter()
        .map(|contour| {
            let Some(segs) = contour_to_cubic_ring(&contour) else {
                return contour;
            };
            let len = segs.len();
            if len < 3 {
                return contour;
            }
            // Signed polygon area of on-curve vertices (> 0 CCW, < 0 CW).
            let mut area2 = 0.0_f64;
            for i in 0..len {
                let a = segs[i].p0;
                let b = segs[(i + 1) % len].p0;
                area2 += a.x * b.y - b.x * a.y;
            }
            if area2.abs() < 1e-6 {
                return contour;
            }
            let winding_sign = area2.signum();

            let mut cut_before = vec![None::<Point>; len];
            let mut cut_after = vec![None::<Point>; len];
            let mut any_chamfer = false;

            for i in 0..len {
                if segs[i].start_smooth {
                    continue;
                }
                let prev = (i + len - 1) % len;
                let p_prev = segs[prev].p0;
                let p = segs[i].p0;
                let p_next = segs[i].p3;
                let v_in = p - p_prev;
                let v_out = p_next - p;
                let l_in = v_in.hypot();
                let l_out = v_out.hypot();
                if l_in < 32.0 || l_out < 32.0 {
                    continue;
                }
                let turn = angle_between_deg(v_in, v_out);
                if turn < 75.0 {
                    continue;
                }
                // Check convex outer corner matching contour winding.
                let cross = v_in.x * v_out.y - v_in.y * v_out.x;
                if cross * winding_sign <= 0.0 {
                    continue;
                }
                let d = chamfer_size.min(l_in * 0.4).min(l_out * 0.4);
                let pb = quantize_point(p - (v_in / l_in) * d, step);
                let pa = quantize_point(p + (v_out / l_out) * d, step);
                if pb.distance(p_prev) >= step
                    && pa.distance(p_next) >= step
                    && pb.distance(pa) >= step
                {
                    cut_before[i] = Some(pb);
                    cut_after[i] = Some(pa);
                    any_chamfer = true;
                }
            }

            if !any_chamfer {
                return contour;
            }

            let mut out_segs: Vec<CubicSeg> = Vec::with_capacity(len * 2);
            for i in 0..len {
                let next = (i + 1) % len;
                let orig = segs[i];
                let new_p0 = cut_after[i].unwrap_or(orig.p0);
                let new_p3 = cut_before[next].unwrap_or(orig.p3);
                let seg = if orig.is_line {
                    CubicSeg {
                        p0: new_p0,
                        h1: new_p0,
                        h2: new_p3,
                        p3: new_p3,
                        start_smooth: false,
                        is_line: true,
                    }
                } else {
                    let dp0 = new_p0 - orig.p0;
                    let dp3 = new_p3 - orig.p3;
                    CubicSeg {
                        p0: new_p0,
                        h1: quantize_point(orig.h1 + dp0, step),
                        h2: quantize_point(orig.h2 + dp3, step),
                        p3: new_p3,
                        start_smooth: cut_after[i].is_none() && orig.start_smooth,
                        is_line: false,
                    }
                };
                out_segs.push(seg);
                if let (Some(pb), Some(pa)) = (cut_before[next], cut_after[next]) {
                    out_segs.push(CubicSeg {
                        p0: pb,
                        h1: pb,
                        h2: pa,
                        p3: pa,
                        start_smooth: false,
                        is_line: true,
                    });
                }
            }

            mixed_ring_to_contour(&out_segs)
        })
        .collect()
}

fn mixed_ring_to_contour(segs: &[CubicSeg]) -> DrawingContour {
    let n = segs.len();
    let mut points = Vec::with_capacity(n * 3);
    for i in 0..n {
        let prev = (i + n - 1) % n;
        let seg = &segs[i];
        points.push(DrawingPoint {
            x: seg.p0.x,
            y: seg.p0.y,
            kind: if segs[prev].is_line {
                DrawingPointType::Line
            } else {
                DrawingPointType::Curve
            },
            smooth: seg.start_smooth,
        });
        if !seg.is_line {
            points.push(DrawingPoint {
                x: seg.h1.x,
                y: seg.h1.y,
                kind: DrawingPointType::Offcurve,
                smooth: false,
            });
            points.push(DrawingPoint {
                x: seg.h2.x,
                y: seg.h2.y,
                kind: DrawingPointType::Offcurve,
                smooth: false,
            });
        }
    }
    DrawingContour { points }
}

fn cross2(a: kurbo::Vec2, b: kurbo::Vec2) -> f64 {
    a.x * b.y - a.y * b.x
}

fn segments_intersect_2d(
    a0: kurbo::Point,
    a1: kurbo::Point,
    b0: kurbo::Point,
    b1: kurbo::Point,
) -> bool {
    if a0.x.max(a1.x) < b0.x.min(b1.x) - 1e-6
        || b0.x.max(b1.x) < a0.x.min(a1.x) - 1e-6
        || a0.y.max(a1.y) < b0.y.min(b1.y) - 1e-6
        || b0.y.max(b1.y) < a0.y.min(a1.y) - 1e-6
    {
        return false;
    }
    let r = a1 - a0;
    let s = b1 - b0;
    let denom = cross2(r, s);
    let qmp = b0 - a0;
    if denom.abs() > 1e-9 {
        let t = cross2(qmp, s) / denom;
        let u = cross2(qmp, r) / denom;
        return t > 1e-4 && t < 1.0 - 1e-4 && u > 1e-4 && u < 1.0 - 1e-4;
    }
    let r_len = r.hypot();
    let s_len = s.hypot();
    if r_len < 1e-6 || s_len < 1e-6 {
        return false;
    }
    let perp = cross2(qmp, r).abs() / r_len;
    if perp > 1e-2 {
        return false;
    }
    let u_dir = r / r_len;
    let tb0 = (b0 - a0).dot(u_dir);
    let tb1 = (b1 - a0).dot(u_dir);
    let lo = tb0.min(tb1).max(0.0);
    let hi = tb0.max(tb1).min(r_len);
    hi - lo > 0.5
}

fn cubic_seg_has_intra_loop(seg: &CubicSeg) -> bool {
    if seg.is_line {
        return false;
    }
    let p0 = seg.p0.to_vec2();
    let p1 = seg.h1.to_vec2();
    let p2 = seg.h2.to_vec2();
    let p3 = seg.p3.to_vec2();
    let a = -p0 + 3.0 * p1 - 3.0 * p2 + p3;
    let b = 3.0 * p0 - 6.0 * p1 + 3.0 * p2;
    let c = -3.0 * p0 + 3.0 * p1;
    let ab = cross2(a, b);
    if ab.abs() <= 1e-9 {
        return false;
    }
    let ac = cross2(a, c);
    let bc = cross2(b, c);
    let s = -ac / ab;
    let p = s * s - bc / ab;
    let disc = s * s - 4.0 * p;
    if disc > 1e-9 {
        let sq = disc.sqrt();
        let t1 = 0.5 * (s - sq);
        let t2 = 0.5 * (s + sq);
        t1 > 1e-3 && t2 < 1.0 - 1e-3 && (t2 - t1) > 1e-3
    } else if disc >= -1e-7 {
        let tc = 0.5 * s;
        if tc > 1e-3 && tc < 1.0 - 1e-3 {
            let chord = seg.p0.distance(seg.p3);
            let deriv = 3.0 * a * tc * tc + 2.0 * b * tc + c;
            deriv.hypot() < 1e-3 * chord.max(1.0)
        } else {
            false
        }
    } else {
        false
    }
}

fn cubic_seg_violates_magic_triangle(seg: &CubicSeg) -> bool {
    if seg.is_line {
        return false;
    }
    let chord = seg.p3 - seg.p0;
    let chord_len = chord.hypot();
    if chord_len < 2.0 {
        return false;
    }
    if cubic_handles_self_cross(seg.p0, seg.h1, seg.h2, seg.p3) {
        return true;
    }
    let u1 = seg.h1 - seg.p0;
    let u2 = seg.h2 - seg.p3;
    let l1 = u1.hypot();
    let l2 = u2.hypot();
    if (l1 >= 2.0 && u1.dot(chord) < -0.25 * l1 * chord_len)
        || (l2 >= 2.0 && (-u2).dot(chord) < -0.25 * l2 * chord_len)
    {
        return true;
    }
    let s1 = cross2(chord, u1);
    let s2 = cross2(chord, u2);
    if s1 * s2 > 0.0 {
        let ray_denom = cross2(u1, u2);
        if ray_denom.abs() > 1e-9 {
            let alpha = cross2(chord, u2) / ray_denom;
            let beta = cross2(chord, u1) / ray_denom;
            if alpha > 0.0
                && beta > 0.0
                && ((alpha < 0.98 && (1.0 - alpha) * l1 > 1.0)
                    || (beta < 0.98 && (1.0 - beta) * l2 > 1.0))
            {
                return true;
            }
        }
    }
    false
}

fn count_ring_self_intersections(segs: &[CubicSeg], samples_per_cubic: u32) -> Vec<(usize, usize)> {
    use kurbo::{CubicBez, ParamCurve as _};
    use std::collections::BTreeSet;

    let mut seen = BTreeSet::<(usize, usize)>::new();
    let mut ring_edges: Vec<(usize, kurbo::Point, kurbo::Point)> =
        Vec::with_capacity(segs.len() * samples_per_cubic as usize);
    for (seg_idx, seg) in segs.iter().enumerate() {
        if cubic_seg_has_intra_loop(seg) {
            seen.insert((seg_idx, seg_idx));
        }
        if seg.is_line {
            if seg.p0.distance_squared(seg.p3) > 1e-10 {
                ring_edges.push((seg_idx, seg.p0, seg.p3));
            }
        } else {
            let bez = CubicBez::new(seg.p0, seg.h1, seg.h2, seg.p3);
            let mut prev = seg.p0;
            for step in 1..=samples_per_cubic {
                let cur = bez.eval(f64::from(step) / f64::from(samples_per_cubic));
                if prev.distance_squared(cur) > 1e-10 {
                    ring_edges.push((seg_idx, prev, cur));
                    prev = cur;
                }
            }
        }
    }
    let m = ring_edges.len();
    for (i, &(seg_a, a0, a1)) in ring_edges.iter().enumerate() {
        for (j, &(seg_b, b0, b1)) in ring_edges.iter().enumerate().skip(i + 1) {
            if j == i + 1 || (i == 0 && j + 1 == m) {
                continue;
            }
            let key = (seg_a.min(seg_b), seg_a.max(seg_b));
            if seen.contains(&key) {
                continue;
            }
            if segments_intersect_2d(a0, a1, b0, b1) {
                seen.insert(key);
            }
        }
    }
    seen.into_iter().collect()
}

fn seg_crosses_ring(
    segs: &[CubicSeg],
    cand_idx: usize,
    cand_seg: &CubicSeg,
    other_idx: usize,
    other_seg: &CubicSeg,
) -> bool {
    use kurbo::{CubicBez, ParamCurve as _, Shape as _};

    let sample_seg = |s: &CubicSeg| -> Vec<kurbo::Point> {
        if s.is_line {
            vec![s.p0, s.p3]
        } else {
            let bez = CubicBez::new(s.p0, s.h1, s.h2, s.p3);
            (0..=12_u32)
                .map(|k| bez.eval(f64::from(k) / 12.0))
                .collect()
        }
    };
    let n = segs.len();
    let c_bez = CubicBez::new(cand_seg.p0, cand_seg.h1, cand_seg.h2, cand_seg.p3);
    let c_bb = c_bez.bounding_box();
    let c_pts = sample_seg(cand_seg);

    // Intra-cubic polyline check.
    let cm = c_pts.len().saturating_sub(1);
    for a in 0..cm {
        for b in (a + 2)..cm {
            if segments_intersect_2d(c_pts[a], c_pts[a + 1], c_pts[b], c_pts[b + 1]) {
                return true;
            }
        }
    }

    for (k, seg_k) in segs.iter().enumerate() {
        if k == cand_idx {
            continue;
        }
        let target = if k == other_idx { other_seg } else { seg_k };
        let t_bb = CubicBez::new(target.p0, target.h1, target.h2, target.p3).bounding_box();
        if c_bb.x1 < t_bb.x0 - 1e-6
            || t_bb.x1 < c_bb.x0 - 1e-6
            || c_bb.y1 < t_bb.y0 - 1e-6
            || t_bb.y1 < c_bb.y0 - 1e-6
        {
            continue;
        }
        let t_pts = sample_seg(target);
        let tm = t_pts.len().saturating_sub(1);
        let is_next = (cand_idx + 1) % n == k;
        let is_prev = (k + 1) % n == cand_idx;
        for a in 0..cm {
            for b in 0..tm {
                if is_next && a + 1 == cm && b == 0 {
                    continue;
                }
                if is_prev && a == 0 && b + 1 == tm {
                    continue;
                }
                if segments_intersect_2d(c_pts[a], c_pts[a + 1], t_pts[b], t_pts[b + 1]) {
                    return true;
                }
            }
        }
    }
    false
}

/// Audit a glyph's contours for straight segments, sharp corners, G1 kinks, G2 curvature jumps,
/// collapsed handles, severe G2 breaks, bunched smooth nodes, non-H/V extremum handles,
/// contour self-intersections, and Magic Triangle violations.
pub fn audit_drawing_contours(contours: &[DrawingContour]) -> CurveAuditReport {
    use crate::outline::curve_ops::{curvature_end, curvature_start};

    let mut report = CurveAuditReport {
        contour_count: contours.len(),
        ..Default::default()
    };

    for contour in contours {
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for point in &contour.points {
            if point.kind == DrawingPointType::Offcurve {
                report.off_curve_count += 1;
            } else {
                report.on_curve_count += 1;
                min_x = min_x.min(point.x);
                min_y = min_y.min(point.y);
                max_x = max_x.max(point.x);
                max_y = max_y.max(point.y);
                if point.kind == DrawingPointType::Line {
                    report.line_segment_count += 1;
                }
                if !point.smooth {
                    report.corner_count += 1;
                }
            }
        }

        let Some(segs) = contour_to_cubic_ring(contour) else {
            continue;
        };
        report.self_intersection_count += count_ring_self_intersections(&segs, 16).len();
        for seg in &segs {
            if cubic_seg_violates_magic_triangle(seg) {
                report.magic_triangle_violation_count += 1;
            }
        }
        let bbox_max = if max_x >= min_x && max_y >= min_y {
            (max_x - min_x).max(max_y - min_y)
        } else {
            0.0
        };
        let bunch_threshold = if bbox_max >= 80.0 { 21.0 } else { 15.0 };
        let n = segs.len();
        for i in 0..n {
            let prev = (i + n - 1) % n;
            let a = &segs[prev];
            let b = &segs[i];

            if !b.is_line {
                let chord = b.p0.distance(b.p3);
                if chord >= 24.0 {
                    let lh1 = (b.h1 - b.p0).hypot();
                    let lh2 = (b.p3 - b.h2).hypot();
                    if lh1 < 0.12 * chord || lh2 < 0.12 * chord {
                        report.collapsed_handle_count += 1;
                    }
                }
            }

            if b.start_smooth
                && segs[(i + 1) % n].start_smooth
                && b.p0.distance(b.p3) < bunch_threshold
            {
                report.bunched_node_count += 1;
            }

            if !b.start_smooth {
                continue;
            }

            if !a.is_line && !b.is_line {
                let l_in = (b.p0 - a.h2).hypot();
                let l_out = (b.h1 - b.p0).hypot();
                let min_l = l_in.min(l_out);
                let max_l = l_in.max(l_out);
                let rel_in = l_in / a.p0.distance(a.p3).max(1.0);
                let rel_out = l_out / b.p0.distance(b.p3).max(1.0);
                if min_l < 1e-6 || (max_l / min_l > 3.5 && rel_in.min(rel_out) < 0.25) {
                    report.collapsed_handle_count += 1;
                }
            }

            let d_in = incoming_tangent(a);
            let d_out = outgoing_tangent(b);
            // Match `analysis::curve::G1_ANGLE_TOL` (0.009 rad ≈ 0.5156°).
            if angle_between_deg(d_in, d_out) > 0.515 {
                report.kink_count += 1;
            }

            let k_in = if a.is_line {
                0.0
            } else {
                curvature_end(a.p0, a.h1, a.h2, a.p3)
            };
            let k_out = if b.is_line {
                0.0
            } else {
                curvature_start(b.p0, b.h1, b.h2, b.p3)
            };
            let diff = (k_in - k_out).abs();
            let max_k = k_in.abs().max(k_out.abs());
            let denom = max_k.max(1e-6);
            // Match `analysis::curve::G2_REL_TOL` (0.05 = 5% relative curvature jump).
            if diff / denom > 0.05 {
                report.g1_jump_count += 1;
            }
            if max_k >= 5e-4 && diff / max_k > 0.35 {
                report.severe_g2_break_count += 1;
            }

            let p = b.p0;
            match classify_smooth_hv_extremum(a.p0, p, b.p3, d_in, d_out) {
                ExtremumLock::VerticalX => {
                    if (a.h2.x - p.x).abs() > 0.5 || (b.h1.x - p.x).abs() > 0.5 {
                        report.non_hv_extrema_count += 1;
                    }
                }
                ExtremumLock::HorizontalY => {
                    if (a.h2.y - p.y).abs() > 0.5 || (b.h1.y - p.y).abs() > 0.5 {
                        report.non_hv_extrema_count += 1;
                    }
                }
                ExtremumLock::None => {}
            }
        }
    }

    report
}

fn orient_ink_gray(gray: &image::GrayImage, invert: bool) -> image::GrayImage {
    if !invert {
        return gray.clone();
    }
    let (w, h) = gray.dimensions();
    let mut out = image::GrayImage::new(w, h);
    for (x, y, px) in gray.enumerate_pixels() {
        out.put_pixel(x, y, image::Luma([255 - px.0[0]]));
    }
    out
}

/// Compute a deterministic ink/background threshold for an ink-dark grayscale image.
///
/// Crisp bilevel images (`max - min >= 200` and `< 5%` mid-gray pixels) return `128` so
/// synthetic 50%-ink registration tests align cleanly; soft scans use Otsu clamped to `92..=164`.
fn compute_ink_threshold(ink_gray: &image::GrayImage) -> u8 {
    let mut hist = [0_u64; 256];
    let mut min_v = 255_u8;
    let mut max_v = 0_u8;
    let mut mid_gray = 0_u64;
    let mut total = 0_u64;
    for px in ink_gray.pixels() {
        let v = px.0[0];
        hist[usize::from(v)] += 1;
        min_v = min_v.min(v);
        max_v = max_v.max(v);
        if (40..=215).contains(&v) {
            mid_gray += 1;
        }
        total += 1;
    }
    if total == 0 {
        return 128;
    }
    if max_v.saturating_sub(min_v) >= 200 && mid_gray.saturating_mul(20) < total {
        return 128;
    }

    let total_f = total as f64;
    let mut sum_all = 0.0_f64;
    for (i, &count) in hist.iter().enumerate() {
        sum_all += (i as f64) * (count as f64);
    }

    let mut sum_bg = 0.0_f64;
    let mut w_bg = 0.0_f64;
    let mut best_var = -1.0_f64;
    let mut best_threshold = 128_u8;
    for (t, &count) in hist.iter().enumerate() {
        w_bg += count as f64;
        if w_bg <= 0.0 {
            continue;
        }
        let w_fg = total_f - w_bg;
        if w_fg <= 0.0 {
            break;
        }
        sum_bg += (t as f64) * (count as f64);
        let mean_bg = sum_bg / w_bg;
        let mean_fg = (sum_all - sum_bg) / w_fg;
        let diff = mean_bg - mean_fg;
        let between = w_bg * w_fg * diff * diff;
        if between > best_var {
            best_var = between;
            best_threshold = t as u8;
        }
    }
    best_threshold.clamp(92, 164)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum MarchingEdgeKey {
    Horiz(u32, u32),
    Vert(u32, u32),
}

/// Extract deterministic sub-pixel marching-squares iso-contours in pixel coordinates.
///
/// Pixel `(x, y)` sits at center `(x + 0.5, y + 0.5)`, outside pixels are padded to `255.0`,
/// and saddle cases are disambiguated by the 4-corner average.
fn extract_marching_squares_loops(img: &image::GrayImage, iso: f64) -> Vec<Vec<kurbo::Point>> {
    use std::collections::BTreeMap;

    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let sample = |x: i64, y: i64| -> f64 {
        if x >= 0 && y >= 0 && x < i64::from(w) && y < i64::from(h) {
            f64::from(img.get_pixel(x as u32, y as u32).0[0])
        } else {
            255.0
        }
    };
    let interp = |v0: f64, v1: f64| -> f64 {
        let denom = v1 - v0;
        if denom.abs() < 1e-12 {
            0.5
        } else {
            ((iso - v0) / denom).clamp(0.0, 1.0)
        }
    };

    let mut edges: BTreeMap<MarchingEdgeKey, (MarchingEdgeKey, kurbo::Point)> = BTreeMap::new();
    for iy in 0..=h {
        let y_i = i64::from(iy);
        let yf = f64::from(iy);
        for ix in 0..=w {
            let x_i = i64::from(ix);
            let xf = f64::from(ix);
            let tl = sample(x_i - 1, y_i - 1);
            let tr = sample(x_i, y_i - 1);
            let br = sample(x_i, y_i);
            let bl = sample(x_i - 1, y_i);
            let mask = u8::from(tl < iso)
                | (u8::from(tr < iso) << 1)
                | (u8::from(br < iso) << 2)
                | (u8::from(bl < iso) << 3);
            if mask == 0 || mask == 15 {
                continue;
            }

            let top_k = MarchingEdgeKey::Horiz(ix, iy);
            let right_k = MarchingEdgeKey::Vert(ix + 1, iy);
            let bot_k = MarchingEdgeKey::Horiz(ix, iy + 1);
            let left_k = MarchingEdgeKey::Vert(ix, iy);

            let top_p = || kurbo::Point::new(xf - 0.5 + interp(tl, tr), yf - 0.5);
            let right_p = || kurbo::Point::new(xf + 0.5, yf - 0.5 + interp(tr, br));
            let bot_p = || kurbo::Point::new(xf - 0.5 + interp(bl, br), yf + 0.5);
            let left_p = || kurbo::Point::new(xf - 0.5, yf - 0.5 + interp(tl, bl));

            // Directed segments keep ink on the left in y-down space (CCW exterior in y-up space).
            let mut emit = |from_k: MarchingEdgeKey, to_k: MarchingEdgeKey, pt: kurbo::Point| {
                edges.insert(from_k, (to_k, pt));
            };
            match mask {
                1 => emit(left_k, top_k, left_p()),
                2 => emit(top_k, right_k, top_p()),
                3 => emit(left_k, right_k, left_p()),
                4 => emit(right_k, bot_k, right_p()),
                5 => {
                    if 0.25 * (tl + tr + br + bl) < iso {
                        emit(left_k, bot_k, left_p());
                        emit(right_k, top_k, right_p());
                    } else {
                        emit(left_k, top_k, left_p());
                        emit(right_k, bot_k, right_p());
                    }
                }
                6 => emit(top_k, bot_k, top_p()),
                7 => emit(left_k, bot_k, left_p()),
                8 => emit(bot_k, left_k, bot_p()),
                9 => emit(bot_k, top_k, bot_p()),
                10 => {
                    if 0.25 * (tl + tr + br + bl) < iso {
                        emit(top_k, left_k, top_p());
                        emit(bot_k, right_k, bot_p());
                    } else {
                        emit(top_k, right_k, top_p());
                        emit(bot_k, left_k, bot_p());
                    }
                }
                11 => emit(bot_k, right_k, bot_p()),
                12 => emit(right_k, left_k, right_p()),
                13 => emit(right_k, top_k, right_p()),
                14 => emit(top_k, left_k, top_p()),
                _ => {}
            }
        }
    }

    let mut loops = Vec::new();
    while let Some((start_k, (mut next_k, first_pt))) = edges.pop_first() {
        let mut pts = vec![first_pt];
        while next_k != start_k {
            let Some((following_k, pt)) = edges.remove(&next_k) else {
                break;
            };
            if pts.last().is_none_or(|prev| prev.distance(pt) > 1e-6) {
                pts.push(pt);
            }
            next_k = following_k;
        }
        if pts.len() >= 2
            && pts
                .first()
                .is_some_and(|f| f.distance(pts[pts.len() - 1]) <= 1e-6)
        {
            pts.pop();
        }
        if pts.len() >= 3 {
            loops.push(pts);
        }
    }
    loops
}

fn signed_polygon_area(pts: &[kurbo::Point]) -> f64 {
    let n = pts.len();
    if n < 3 {
        return 0.0;
    }
    let mut sum = 0.0_f64;
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        sum += a.x * b.y - b.x * a.y;
    }
    0.5 * sum
}

fn polygon_bbox(pts: &[kurbo::Point]) -> (f64, f64, f64, f64) {
    let (mut x0, mut y0, mut x1, mut y1) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for p in pts {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    (x0, y0, x1, y1)
}

fn point_in_polygon(pt: kurbo::Point, poly: &[kurbo::Point]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let pi = poly[i];
        let pj = poly[j];
        if ((pi.y > pt.y) != (pj.y > pt.y))
            && (pt.x < (pj.x - pi.x) * (pt.y - pi.y) / (pj.y - pi.y) + pi.x)
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn normalize_winding_by_depth(contours: &mut [Vec<kurbo::Point>]) {
    let n = contours.len();
    let mut depths = vec![0_usize; n];
    for i in 0..n {
        let Some(&probe) = contours[i].first() else {
            continue;
        };
        let mut depth = 0_usize;
        for (j, other) in contours.iter().enumerate() {
            if i != j && point_in_polygon(probe, other) {
                depth += 1;
            }
        }
        depths[i] = depth;
    }
    for (contour, depth) in contours.iter_mut().zip(depths) {
        let area = signed_polygon_area(contour);
        let want_ccw = depth.is_multiple_of(2);
        if (want_ccw && area < 0.0) || (!want_ccw && area > 0.0) {
            contour.reverse();
        }
    }
}

fn point_to_segment_dist_sq(p: kurbo::Point, a: kurbo::Point, b: kurbo::Point) -> f64 {
    let ab = b - a;
    let len2 = ab.hypot2();
    if len2 <= 1e-12 {
        return p.distance_squared(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    let proj = a + ab * t;
    p.distance_squared(proj)
}

fn point_to_polyline_dist(p: kurbo::Point, poly: &[kurbo::Point], closed: bool) -> f64 {
    let n = poly.len();
    if n == 0 {
        return 0.0;
    }
    if n == 1 {
        return p.distance(poly[0]);
    }
    let mut best = f64::INFINITY;
    let seg_count = if closed { n } else { n - 1 };
    for i in 0..seg_count {
        let d2 = point_to_segment_dist_sq(p, poly[i], poly[(i + 1) % n]);
        best = best.min(d2);
    }
    best.sqrt()
}

fn bilinear_sample_gray(img: &image::GrayImage, x: f64, y: f64) -> f64 {
    let (w, h) = img.dimensions();
    let sx = (x - 0.5).clamp(0.0, f64::from(w.saturating_sub(1)));
    let sy = (y - 0.5).clamp(0.0, f64::from(h.saturating_sub(1)));
    let x0 = sx.floor() as u32;
    let y0 = sy.floor() as u32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = sx - f64::from(x0);
    let fy = sy - f64::from(y0);
    let v00 = f64::from(img.get_pixel(x0, y0).0[0]);
    let v10 = f64::from(img.get_pixel(x1, y0).0[0]);
    let v01 = f64::from(img.get_pixel(x0, y1).0[0]);
    let v11 = f64::from(img.get_pixel(x1, y1).0[0]);
    let top = v00 + (v10 - v00) * fx;
    let bot = v01 + (v11 - v01) * fx;
    top + (bot - top) * fy
}

/// Audit traced contours against their calibrated grayscale source crop.
///
/// Combines [`audit_drawing_contours`] with a `2x`-supersampled even-odd filled-mask `IoU` check
/// and a sub-pixel marching-squares boundary nearest-distance check.
pub fn audit_contours_against_raster(
    contours: &[DrawingContour],
    crop_gray: &image::GrayImage,
    calibration: TraceCalibration,
    invert: bool,
) -> CurveAuditReport {
    audit_contours_against_raster_xy(
        contours,
        crop_gray,
        calibration,
        calibration.font_units_per_pixel,
        invert,
    )
}

fn audit_contours_against_raster_xy(
    contours: &[DrawingContour],
    crop_gray: &image::GrayImage,
    calibration: TraceCalibration,
    fupp_x: f64,
    invert: bool,
) -> CurveAuditReport {
    use kurbo::{CubicBez, ParamCurve as _, Point};

    let mut report = audit_drawing_contours(contours);
    let (w, h) = crop_gray.dimensions();
    let fupp = calibration.font_units_per_pixel;
    if w == 0 || h == 0 || !fupp.is_finite() || fupp <= 0.0 || !fupp_x.is_finite() || fupp_x <= 0.0
    {
        return report;
    }

    let ink_gray = orient_ink_gray(crop_gray, invert);
    let threshold = compute_ink_threshold(&ink_gray);
    let iso = f64::from(threshold) + 0.5;

    // 1. Scanline even-odd filled-mask IoU at 2x pixel supersampling (1x for oversized >512 crops).
    let ss: u32 = if w.max(h) <= 512 { 2 } else { 1 };
    let sw = (w * ss) as usize;
    let sh = (h * ss) as usize;
    let inv_fupp_x = 1.0 / fupp_x;
    let inv_fupp = 1.0 / fupp;
    let font_to_px = |p: Point| -> Point {
        Point::new(
            (p.x - calibration.font_x_at_left) * inv_fupp_x,
            calibration.pixel_baseline_y - (p.y - calibration.font_baseline_y) * inv_fupp,
        )
    };

    let mut poly_edges: Vec<(Point, Point)> = Vec::new();
    for contour in contours {
        let Some(segs) = contour_to_cubic_ring(contour) else {
            continue;
        };
        for seg in &segs {
            if seg.is_line {
                poly_edges.push((font_to_px(seg.p0), font_to_px(seg.p3)));
            } else {
                let bez = CubicBez::new(seg.p0, seg.h1, seg.h2, seg.p3);
                let mut prev = font_to_px(seg.p0);
                for k in 1..=16_u32 {
                    let cur = font_to_px(bez.eval(f64::from(k) / 16.0));
                    poly_edges.push((prev, cur));
                    prev = cur;
                }
            }
        }
    }

    let mut intersection = 0_u64;
    let mut union = 0_u64;
    let mut xs: Vec<f64> = Vec::new();
    let mut vec_row = vec![false; sw];
    let ss_f = f64::from(ss);
    for sy in 0..sh {
        let py = (sy as f64 + 0.5) / ss_f;
        xs.clear();
        for &(a, b) in &poly_edges {
            if (a.y <= py && b.y > py) || (b.y <= py && a.y > py) {
                let t = (py - a.y) / (b.y - a.y);
                xs.push(a.x + t * (b.x - a.x));
            }
        }
        xs.sort_by(f64::total_cmp);
        vec_row.fill(false);
        let sw_i64 = i64::try_from(sw).unwrap_or(i64::MAX);
        for &[x0, x1] in xs.as_chunks::<2>().0 {
            if x1 <= x0 {
                continue;
            }
            let start_i = (x0 * ss_f - 0.5).ceil() as i64;
            let end_i = (x1 * ss_f - 0.5).floor() as i64;
            if end_i < start_i {
                continue;
            }
            let clamped_lo = start_i.max(0) as usize;
            let clamped_hi = (end_i + 1).clamp(0, sw_i64) as usize;
            if clamped_lo < clamped_hi {
                vec_row[clamped_lo..clamped_hi].fill(true);
            }
            let total_span = (end_i - start_i + 1) as u64;
            let inside_span = clamped_hi.saturating_sub(clamped_lo) as u64;
            union += total_span.saturating_sub(inside_span);
        }
        for (sx, &v_in) in vec_row.iter().enumerate() {
            let px = (sx as f64 + 0.5) / ss_f;
            let r_in = bilinear_sample_gray(&ink_gray, px, py) < iso;
            if v_in && r_in {
                intersection += 1;
            }
            if v_in || r_in {
                union += 1;
            }
        }
    }
    let iou = if union > 0 {
        ((intersection as f64 / union as f64) * 1000.0).round() as u32
    } else {
        0
    };
    report.raster_iou_permille = Some(iou.min(1_000));

    // 2. Sub-pixel marching-squares boundary nearest-distance check.
    let raw_loops = extract_marching_squares_loops(&ink_gray, iso);
    let mut font_loops: Vec<Vec<Point>> = raw_loops
        .into_iter()
        .map(|pts| {
            pts.into_iter()
                .map(|p| {
                    Point::new(
                        calibration.font_x_at_left + p.x * fupp_x,
                        calibration.font_baseline_y + (calibration.pixel_baseline_y - p.y) * fupp,
                    )
                })
                .collect()
        })
        .collect();
    let kept_loops: Vec<Vec<Point>> = font_loops
        .iter()
        .filter(|pts| {
            let (x0, y0, x1, y1) = polygon_bbox(pts);
            (x1 - x0) >= 4.0 && (y1 - y0) >= 4.0 && signed_polygon_area(pts).abs() >= 12.0
        })
        .cloned()
        .collect();
    if !kept_loops.is_empty() {
        font_loops = kept_loops;
    }

    let mut iso_segs: Vec<(Point, Point)> = Vec::new();
    for pts in &font_loops {
        let n = pts.len();
        for i in 0..n {
            iso_segs.push((pts[i], pts[(i + 1) % n]));
        }
    }
    if iso_segs.is_empty() {
        return report;
    }

    let mut global_max_err = 0.0_f64;
    let mut saw_segment = false;
    for contour in contours {
        let Some(segs) = contour_to_cubic_ring(contour) else {
            continue;
        };
        for seg in &segs {
            saw_segment = true;
            let bez = CubicBez::new(seg.p0, seg.h1, seg.h2, seg.p3);
            let mut seg_max_err = 0.0_f64;
            for k in 0..=16_u32 {
                let t = f64::from(k) / 16.0;
                let sample = if seg.is_line {
                    seg.p0.lerp(seg.p3, t)
                } else {
                    bez.eval(t)
                };
                let mut best_d2 = f64::INFINITY;
                for &(a, b) in &iso_segs {
                    let d2 = point_to_segment_dist_sq(sample, a, b);
                    if d2 < best_d2 {
                        best_d2 = d2;
                    }
                }
                seg_max_err = seg_max_err.max(best_d2.sqrt());
            }
            global_max_err = global_max_err.max(seg_max_err);
            if seg_max_err > 12.0 {
                report.mismatch_segment_count += 1;
            }
        }
    }
    if saw_segment {
        report.max_boundary_error_units = Some(global_max_err.round() as u32);
    }

    report
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AnchorKind {
    ExtremumX,
    ExtremumY,
    Corner,
    Free,
}

#[derive(Clone, Copy, Debug)]
struct SmoothAnchor {
    idx: usize,
    kind: AnchorKind,
    /// Incoming tangent direction at `idx` (equals `out_tangent` for smooth anchors).
    tangent: kurbo::Vec2,
    /// Outgoing tangent direction at `idx` (independent of `tangent` for `Corner` anchors).
    out_tangent: kurbo::Vec2,
}

fn resample_closed_ring(pts: &[kurbo::Point], min_samples: usize) -> Vec<kurbo::Point> {
    let n = pts.len();
    if n < 3 {
        return pts.to_vec();
    }
    let mut cum = Vec::with_capacity(n + 1);
    cum.push(0.0_f64);
    for i in 0..n {
        let d = pts[i].distance(pts[(i + 1) % n]);
        cum.push(cum[i] + d);
    }
    let perim = cum[n];
    if perim <= 1e-6 {
        return pts.to_vec();
    }
    let ds = (perim / 32.0).clamp(0.75, 2.0);
    let count = ((perim / ds).round() as usize).max(min_samples);
    let step = perim / count as f64;
    let mut out = Vec::with_capacity(count);
    let mut seg = 0_usize;
    for k in 0..count {
        let target = k as f64 * step;
        while seg + 1 < n && cum[seg + 1] < target {
            seg += 1;
        }
        let seg_len = (cum[seg + 1] - cum[seg]).max(1e-9);
        let t = ((target - cum[seg]) / seg_len).clamp(0.0, 1.0);
        out.push(pts[seg].lerp(pts[(seg + 1) % n], t));
    }
    out
}

fn taubin_smooth_ring(orig: &[kurbo::Point], max_disp: f64) -> Vec<kurbo::Point> {
    let n = orig.len();
    if n < 4 {
        return orig.to_vec();
    }
    let mut pts = orig.to_vec();
    let mut tmp = vec![kurbo::Point::ZERO; n];
    let clamp_to_orig = |candidate: kurbo::Point, anchor: kurbo::Point| -> kurbo::Point {
        let delta = candidate - anchor;
        let len = delta.hypot();
        if len > max_disp && len > 1e-9 {
            anchor + delta * (max_disp / len)
        } else {
            candidate
        }
    };
    for _ in 0..8 {
        for i in 0..n {
            let prev = pts[(i + n - 1) % n];
            let next = pts[(i + 1) % n];
            let lap = prev.midpoint(next) - pts[i];
            tmp[i] = clamp_to_orig(pts[i] + lap * 0.45, orig[i]);
        }
        for i in 0..n {
            let prev = tmp[(i + n - 1) % n];
            let next = tmp[(i + 1) % n];
            let lap = prev.midpoint(next) - tmp[i];
            pts[i] = clamp_to_orig(tmp[i] + lap * (-0.473), orig[i]);
        }
    }
    pts
}

fn compute_ring_tangents(pts: &[kurbo::Point]) -> Vec<kurbo::Vec2> {
    let n = pts.len();
    if n == 0 {
        return Vec::new();
    }
    let w1 = (n / 20).clamp(1, 2);
    let w2 = (w1 * 2).min((n / 6).max(1)).max(w1);
    let mut tangents = Vec::with_capacity(n);
    for k in 0..n {
        let v1 = pts[(k + w1) % n] - pts[(k + n - w1) % n];
        let v2 = pts[(k + w2) % n] - pts[(k + n - w2) % n];
        let v = v1 + v2 * 0.5;
        let len = v.hypot();
        if len > 1e-9 {
            tangents.push(v / len);
        } else {
            let fb = pts[(k + 1) % n] - pts[(k + n - 1) % n];
            let fl = fb.hypot();
            tangents.push(if fl > 1e-9 {
                fb / fl
            } else {
                kurbo::Vec2::new(1.0, 0.0)
            });
        }
    }
    tangents
}

/// Cyclic 1D topological persistence pruning of local minima and maxima.
fn cyclic_prominent_extrema(vals: &[f64], prominence: f64) -> Vec<(usize, bool)> {
    let n = vals.len();
    if n < 4 {
        return Vec::new();
    }

    // Compress consecutive near-equal plateaus into runs `(start_idx, len, val)`.
    let mut runs: Vec<(usize, usize, f64)> = Vec::new();
    for (i, &v) in vals.iter().enumerate() {
        if let Some(last) = runs.last_mut()
            && (v - last.2).abs() <= 1e-9
        {
            last.1 += 1;
        } else {
            runs.push((i, 1, v));
        }
    }
    if runs.len() > 1 && (runs[0].2 - runs[runs.len() - 1].2).abs() <= 1e-9 {
        let tail = runs.pop().expect("non-empty");
        runs[0].0 = tail.0;
        runs[0].1 += tail.1;
    }
    let m = runs.len();
    if m < 2 {
        return Vec::new();
    }

    let mut extrema: Vec<(usize, f64, bool)> = Vec::new();
    for r in 0..m {
        let prev_v = runs[(r + m - 1) % m].2;
        let cur_v = runs[r].2;
        let next_v = runs[(r + 1) % m].2;
        let mid_idx = (runs[r].0 + runs[r].1 / 2) % n;
        if cur_v > prev_v && cur_v > next_v {
            extrema.push((mid_idx, cur_v, true));
        } else if cur_v < prev_v && cur_v < next_v {
            extrema.push((mid_idx, cur_v, false));
        }
    }

    while extrema.len() > 2 {
        let len = extrema.len();
        let mut best_i = 0_usize;
        let mut best_amp = f64::INFINITY;
        for i in 0..len {
            let next = (i + 1) % len;
            let amp = (extrema[i].1 - extrema[next].1).abs();
            if amp < best_amp {
                best_amp = amp;
                best_i = i;
            }
        }
        if best_amp >= prominence {
            break;
        }
        let next = (best_i + 1) % len;
        let prev = (best_i + len - 1) % len;
        let after = (next + 1) % len;
        // When canceling a shallow dimple between two nearly-level twin lobes, center the
        // surviving extremum across the plateau rather than leaving it lopsided on one side.
        if len >= 4 {
            let (lobe_keep, lobe_drop, span_from_keep) = if extrema[best_i].2 {
                // `best_i` is max (`v_max`), flanked by two mins `prev` and `next`: `prev` survives.
                let dist = (extrema[next].0 + n - extrema[prev].0) % n;
                (prev, next, dist)
            } else {
                // `next` is max (`v_max`), flanked by two mins `best_i` and `after`: `after` survives.
                let dist = (extrema[after].0 + n - extrema[best_i].0) % n;
                (after, best_i, dist)
            };
            if (extrema[lobe_keep].1 - extrema[lobe_drop].1).abs() <= prominence * 0.65
                && span_from_keep < n / 2
            {
                let start = if lobe_keep == prev {
                    extrema[prev].0
                } else {
                    extrema[best_i].0
                };
                let mid = (start + span_from_keep / 2) % n;
                extrema[lobe_keep].0 = mid;
                extrema[lobe_keep].1 = vals[mid];
            }
        }
        if best_i < next {
            extrema.remove(next);
            extrema.remove(best_i);
        } else {
            extrema.remove(best_i);
            extrema.remove(0);
        }
    }

    extrema
        .into_iter()
        .map(|(idx, _, is_max)| (idx, is_max))
        .collect()
}

fn snap_unit_tangent_hv(v: kurbo::Vec2, snap_deg: f64) -> kurbo::Vec2 {
    let len = v.hypot();
    if len <= 1e-9 {
        return kurbo::Vec2::new(1.0, 0.0);
    }
    let u = v / len;
    let tan_lim = snap_deg.to_radians().tan();
    if u.x.abs() <= u.y.abs() * tan_lim {
        kurbo::Vec2::new(0.0, if u.y >= 0.0 { 1.0 } else { -1.0 })
    } else if u.y.abs() <= u.x.abs() * tan_lim {
        kurbo::Vec2::new(if u.x >= 0.0 { 1.0 } else { -1.0 }, 0.0)
    } else {
        u
    }
}

fn signed_turn_deg(a: kurbo::Vec2, b: kurbo::Vec2) -> f64 {
    let la = a.hypot();
    let lb = b.hypot();
    if la < 1e-9 || lb < 1e-9 {
        return 0.0;
    }
    let ua = a / la;
    let ub = b / lb;
    cross2(ua, ub).atan2(ua.dot(ub)).to_degrees()
}

/// Detect localized sharp concave corners (ink on the left => negative signed turn) along a
/// resampled boundary ring, returning `Corner` anchors with independent incoming/outgoing tangents.
fn detect_concave_corner_anchors(
    pts: &[kurbo::Point],
    perim: f64,
    bbox_max: f64,
    is_clean_profile: bool,
) -> Vec<SmoothAnchor> {
    let n = pts.len();
    if n < 12 || bbox_max < 55.0 || perim < 140.0 {
        return Vec::new();
    }
    let avg_ds = (perim / n as f64).max(0.5);
    let w_arc = if is_clean_profile { 16.0 } else { 20.0 };
    let w = ((w_arc / avg_ds).round() as usize).clamp(2, (n / 8).max(2));
    let w_tight = (w / 2).max(1);
    let concave_deg = if is_clean_profile { 64.0 } else { 62.0 };
    let tight_min_deg = if is_clean_profile { 46.0 } else { 44.0 };

    let mut theta = vec![0.0_f64; n];
    let mut theta_tight = vec![0.0_f64; n];
    for k in 0..n {
        let v_in = pts[k] - pts[(k + n - w) % n];
        let v_out = pts[(k + w) % n] - pts[k];
        theta[k] = signed_turn_deg(v_in, v_out);

        let vt_in = pts[k] - pts[(k + n - w_tight) % n];
        let vt_out = pts[(k + w_tight) % n] - pts[k];
        theta_tight[k] = signed_turn_deg(vt_in, vt_out);
    }

    let mut is_cand = vec![false; n];
    let mut score = vec![0.0_f64; n];
    for k in 0..n {
        let th = theta[k];
        let th_t = theta_tight[k];
        let flank_prev = (-theta[(k + n - w) % n]).max(0.0);
        let flank_next = (-theta[(k + w) % n]).max(0.0);
        let flank_ratio = (flank_prev + flank_next) / (-th).max(1e-6);
        let ratio = (-th_t) / (-th).max(1e-6);
        // A true sharp corner concentrates most of its bend inside the tight half-window
        // (`ratio >= 0.68`), whereas a smooth round waist spreads curvature evenly (`ratio ≈ 0.50`).
        // Also catch crisp serif-to-stem junctions (`>= 50°`, `ratio >= 0.70`, flat flanks `<= 0.42`).
        let sharp_crotch = th <= -concave_deg
            && flank_ratio < 0.95
            && ((th_t <= -tight_min_deg && ratio >= 0.68)
                || (th <= -92.0 && th_t <= -42.0 && ratio >= 0.56));
        let crisp_serif_junction = is_clean_profile
            && th <= -50.0
            && th_t <= -35.0
            && ratio >= 0.70
            && flank_ratio <= 0.42;
        if !(sharp_crotch || crisp_serif_junction) {
            continue;
        }
        is_cand[k] = true;
        score[k] = (-th_t) + 0.6 * (-th);
    }

    // Non-maximum suppression within `±(w + 2)` samples around the cyclic ring.
    let nms_rad = w + 2;
    let mut peaks = Vec::new();
    for k in 0..n {
        if !is_cand[k] {
            continue;
        }
        let mut is_best = true;
        for off in 1..=nms_rad {
            let l = (k + n - off) % n;
            let r = (k + off) % n;
            if (is_cand[l] && score[l] > score[k]) || (is_cand[r] && score[r] >= score[k]) {
                is_best = false;
                break;
            }
        }
        if is_best {
            let off_lo = (w / 4).max(1);
            let off_hi = w.max(off_lo + 2).min(n / 4);
            let raw_in = pts[(k + n - off_lo) % n] - pts[(k + n - off_hi) % n];
            let raw_out = pts[(k + off_hi) % n] - pts[(k + off_lo) % n];
            let t_in = snap_unit_tangent_hv(raw_in, 7.0);
            let t_out = snap_unit_tangent_hv(raw_out, 7.0);
            peaks.push(SmoothAnchor {
                idx: k,
                kind: AnchorKind::Corner,
                tangent: t_in,
                out_tangent: t_out,
            });
        }
    }
    peaks
}

fn span_straight_corridor_dev(pts: &[kurbo::Point], start: usize, end: usize) -> Option<f64> {
    let n = pts.len();
    let steps = if end > start {
        end - start
    } else {
        n - start + end
    };
    if steps < 2 {
        return Some(0.0);
    }
    let a = pts[start];
    let b = pts[end];
    let ab = b - a;
    let len = ab.hypot();
    if len < 1e-6 {
        return None;
    }
    let dir = ab / len;
    let mut prev_proj = 0.0_f64;
    let mut max_perp = 0.0_f64;
    for s in 1..steps {
        let p = pts[(start + s) % n];
        let rel = p - a;
        let proj = rel.dot(dir);
        if proj < prev_proj - 4.0 || proj < -4.0 || proj > len + 4.0 {
            return None;
        }
        prev_proj = prev_proj.max(proj);
        let perp = cross2(rel, dir).abs();
        max_perp = max_perp.max(perp);
    }
    Some(max_perp)
}

fn select_smooth_anchors(
    pts: &[kurbo::Point],
    tangents: &[kurbo::Vec2],
    is_clean_profile: bool,
    preserve_concave_corners: bool,
) -> Vec<SmoothAnchor> {
    let n = pts.len();
    if n < 4 {
        return Vec::new();
    }
    let (x0, y0, x1, y1) = polygon_bbox(pts);
    let bbox_w = (x1 - x0).max(1.0);
    let bbox_h = (y1 - y0).max(1.0);
    let bbox_max = bbox_w.max(bbox_h);

    let mut cum = vec![0.0_f64; n + 1];
    for i in 0..n {
        cum[i + 1] = cum[i] + pts[i].distance(pts[(i + 1) % n]);
    }
    let perim = cum[n].max(1.0);
    let cyclic_arc_dist = |a: usize, b: usize| -> f64 {
        if b >= a {
            cum[b] - cum[a]
        } else {
            (perim - cum[a]) + cum[b]
        }
    };

    let xs: Vec<f64> = pts.iter().map(|p| p.x).collect();
    let ys: Vec<f64> = pts.iter().map(|p| p.y).collect();
    let (min_prom, max_prom, prom_frac) = if bbox_max < 80.0 {
        (3.0, 10.0, 0.038)
    } else if is_clean_profile {
        (5.5, 16.0, 0.042)
    } else {
        (7.5, 24.0, 0.045)
    };
    let prom_x = (prom_frac * bbox_w).clamp(min_prom, max_prom);
    let prom_y = (prom_frac * bbox_h).clamp(min_prom, max_prom);

    let make_x_anchor = |idx: usize| -> SmoothAnchor {
        let t = tangents[idx];
        let sy = if t.y.abs() >= 1e-6 {
            t.y.signum()
        } else {
            (pts[(idx + 2) % n].y - pts[(idx + n - 2) % n].y).signum()
        };
        let axis = kurbo::Vec2::new(0.0, if sy == 0.0 { 1.0 } else { sy });
        if angle_between_deg(t, axis) <= 35.0 {
            SmoothAnchor {
                idx,
                kind: AnchorKind::ExtremumX,
                tangent: axis,
                out_tangent: axis,
            }
        } else {
            SmoothAnchor {
                idx,
                kind: AnchorKind::Free,
                tangent: t,
                out_tangent: t,
            }
        }
    };
    let make_y_anchor = |idx: usize| -> SmoothAnchor {
        let t = tangents[idx];
        let sx = if t.x.abs() >= 1e-6 {
            t.x.signum()
        } else {
            (pts[(idx + 2) % n].x - pts[(idx + n - 2) % n].x).signum()
        };
        let axis = kurbo::Vec2::new(if sx == 0.0 { 1.0 } else { sx }, 0.0);
        if angle_between_deg(t, axis) <= 35.0 {
            SmoothAnchor {
                idx,
                kind: AnchorKind::ExtremumY,
                tangent: axis,
                out_tangent: axis,
            }
        } else {
            SmoothAnchor {
                idx,
                kind: AnchorKind::Free,
                tangent: t,
                out_tangent: t,
            }
        }
    };

    let mut anchors: Vec<SmoothAnchor> = Vec::new();
    if preserve_concave_corners {
        anchors.extend(detect_concave_corner_anchors(
            pts,
            perim,
            bbox_max,
            is_clean_profile,
        ));
    }
    for (idx, _) in cyclic_prominent_extrema(&xs, prom_x) {
        anchors.push(make_x_anchor(idx));
    }
    for (idx, _) in cyclic_prominent_extrema(&ys, prom_y) {
        anchors.push(make_y_anchor(idx));
    }
    anchors.sort_by_key(|a| a.idx);

    // Deduplicate identical sample indices (Corner takes precedence).
    let mut dedup: Vec<SmoothAnchor> = Vec::with_capacity(anchors.len());
    for a in anchors {
        if let Some(last) = dedup.last_mut()
            && last.idx == a.idx
        {
            if a.kind == AnchorKind::Corner {
                *last = a;
            } else if last.kind != AnchorKind::Corner {
                last.kind = AnchorKind::Free;
                last.tangent = tangents[a.idx];
                last.out_tangent = tangents[a.idx];
            }
        } else {
            dedup.push(a);
        }
    }
    let mut anchors = dedup;

    // Coalesce close anchors (Corner always absorbs nearby redundant extrema within `22 u`).
    let min_anchor_dist = if perim < 120.0 {
        (0.22 * perim).min(18.0)
    } else {
        18.0
    };
    let corner_absorb_dist = 22.0_f64.min(0.20 * perim);
    let min_chord_large = if bbox_max >= 80.0 { 21.5 } else { 0.0 };
    let avg_ds = (perim / n as f64).max(0.5);
    let turn_half_win = ((14.0 / avg_ds).round() as usize).clamp(2, n / 4);

    while anchors.len() > 4 {
        let len = anchors.len();
        let mut merge_pos: Option<usize> = None;
        let mut best_dist = f64::INFINITY;
        for i in 0..len {
            let next = (i + 1) % len;
            let arc_d = cyclic_arc_dist(anchors[i].idx, anchors[next].idx);
            let chord_d = pts[anchors[i].idx].distance(pts[anchors[next].idx]);
            let either_corner =
                anchors[i].kind == AnchorKind::Corner || anchors[next].kind == AnchorKind::Corner;
            let both_corner =
                anchors[i].kind == AnchorKind::Corner && anchors[next].kind == AnchorKind::Corner;
            let close = if both_corner {
                arc_d < 10.0 || chord_d < 8.0
            } else if either_corner {
                arc_d < corner_absorb_dist || chord_d < corner_absorb_dist
            } else {
                arc_d < min_anchor_dist || chord_d < min_chord_large
            };
            if close && arc_d < best_dist {
                best_dist = arc_d;
                merge_pos = Some(i);
            }
        }
        let Some(i) = merge_pos else {
            break;
        };
        let next = (i + 1) % len;
        let a = anchors[i];
        let b = anchors[next];
        let steps_between = (b.idx + n - a.idx) % n;
        let mid_idx = (a.idx + steps_between / 2) % n;
        let t_before = tangents[(mid_idx + n - turn_half_win) % n];
        let t_after = tangents[(mid_idx + turn_half_win) % n];
        let local_turn = angle_between_deg(t_before, t_after);

        let mixed_hv = matches!(
            (a.kind, b.kind),
            (AnchorKind::ExtremumX, AnchorKind::ExtremumY)
                | (AnchorKind::ExtremumY, AnchorKind::ExtremumX)
        );
        let replacement = if a.kind == AnchorKind::Corner && b.kind != AnchorKind::Corner {
            a
        } else if b.kind == AnchorKind::Corner && a.kind != AnchorKind::Corner {
            b
        } else if mixed_hv && local_turn > 60.0 {
            let mut best_k = mid_idx;
            let mut best_curv = -1.0_f64;
            let cw = 2.min(n / 6).max(1);
            for step in 0..=steps_between {
                let k = (a.idx + step) % n;
                let curv = angle_between_deg(tangents[(k + n - cw) % n], tangents[(k + cw) % n]);
                if curv > best_curv {
                    best_curv = curv;
                    best_k = k;
                }
            }
            SmoothAnchor {
                idx: best_k,
                kind: AnchorKind::Free,
                tangent: tangents[best_k],
                out_tangent: tangents[best_k],
            }
        } else if a.kind != AnchorKind::Free && b.kind == AnchorKind::Free {
            a
        } else if b.kind != AnchorKind::Free && a.kind == AnchorKind::Free {
            b
        } else {
            let err_a = angle_between_deg(tangents[a.idx], a.tangent);
            let err_b = angle_between_deg(tangents[b.idx], b.tangent);
            if err_a <= err_b { a } else { b }
        };

        if i < next {
            anchors[i] = replacement;
            anchors.remove(next);
        } else {
            anchors[i] = replacement;
            anchors.remove(0);
        }
        anchors.sort_by_key(|a| a.idx);
    }

    // Collapse consecutive same-axis flat-floor / flat-wall extrema ripples (`<= 8.5 u` amplitude),
    // such as `eight`'s 2-node flat base or 3-node flat counter floor, into 1 centered extremum.
    let flat_ripple_tol = 8.5;
    while anchors.len() > 4 {
        let len = anchors.len();
        let mut collapse: Option<(usize, usize, SmoothAnchor)> = None;
        for i in 0..len {
            let next = (i + 1) % len;
            let a = anchors[i];
            let b = anchors[next];
            if a.kind != b.kind
                || !matches!(a.kind, AnchorKind::ExtremumX | AnchorKind::ExtremumY)
                || a.tangent.dot(b.tangent) < 0.85
            {
                continue;
            }
            let pa = pts[a.idx];
            let pb = pts[b.idx];
            let same_level = match a.kind {
                AnchorKind::ExtremumY => (pa.y - pb.y).abs() <= flat_ripple_tol,
                AnchorKind::ExtremumX => (pa.x - pb.x).abs() <= flat_ripple_tol,
                _ => false,
            };
            if !same_level {
                continue;
            }
            // Check every intermediate boundary sample stays within `flat_ripple_tol` of the line.
            let steps = (b.idx + n - a.idx) % n;
            if steps >= n / 2 {
                continue;
            }
            let ref_coord = match a.kind {
                AnchorKind::ExtremumY => 0.5 * (pa.y + pb.y),
                AnchorKind::ExtremumX => 0.5 * (pa.x + pb.x),
                _ => 0.0,
            };
            let stays_flat = (0..=steps).all(|s| {
                let pt = pts[(a.idx + s) % n];
                match a.kind {
                    AnchorKind::ExtremumY => (pt.y - ref_coord).abs() <= flat_ripple_tol,
                    AnchorKind::ExtremumX => (pt.x - ref_coord).abs() <= flat_ripple_tol,
                    _ => false,
                }
            });
            if stays_flat {
                let mid_idx = (a.idx + steps / 2) % n;
                let merged = SmoothAnchor {
                    idx: mid_idx,
                    kind: a.kind,
                    tangent: a.tangent,
                    out_tangent: a.tangent,
                };
                collapse = Some((i, next, merged));
                break;
            }
        }
        let Some((i, next, merged)) = collapse else {
            break;
        };
        if i < next {
            anchors[i] = merged;
            anchors.remove(next);
        } else {
            anchors[i] = merged;
            anchors.remove(0);
        }
        anchors.sort_by_key(|a| a.idx);
    }

    // Straight-corridor pruning: drop intermediate micro-extrema along straight stems, counter
    // walls, and flat baselines (`span >= 48 u`, max perpendicular deviation `<= straight_tol`).
    let straight_tol = if is_clean_profile { 6.5 } else { 7.5 };
    while anchors.len() > 4 {
        let len = anchors.len();
        let mut drop_pos: Option<usize> = None;
        let mut best_dev = f64::INFINITY;
        for i in 0..len {
            if anchors[i].kind == AnchorKind::Corner {
                continue;
            }
            let prev = (i + len - 1) % len;
            let next = (i + 1) % len;
            let a = anchors[prev];
            let b = anchors[next];
            let p_a = pts[a.idx];
            let p_b = pts[b.idx];
            let chord = p_b - p_a;
            if chord.hypot() < 48.0 {
                continue;
            }
            if a.kind != AnchorKind::Corner && angle_between_deg(a.out_tangent, chord) > 22.0 {
                continue;
            }
            if b.kind != AnchorKind::Corner && angle_between_deg(b.tangent, chord) > 22.0 {
                continue;
            }
            if let Some(dev) = span_straight_corridor_dev(pts, a.idx, b.idx)
                && dev <= straight_tol
                && dev < best_dev
            {
                best_dev = dev;
                drop_pos = Some(i);
            }
        }
        let Some(pos) = drop_pos else {
            break;
        };
        anchors.remove(pos);
    }

    // Guarantee at least 4 anchors (top/right/bottom/left for tiny circular eyelets).
    if anchors.len() < 4 {
        let min_x_i = (0..n)
            .min_by(|&a, &b| pts[a].x.total_cmp(&pts[b].x))
            .unwrap_or(0);
        let max_x_i = (0..n)
            .max_by(|&a, &b| pts[a].x.total_cmp(&pts[b].x))
            .unwrap_or(n / 2);
        let min_y_i = (0..n)
            .min_by(|&a, &b| pts[a].y.total_cmp(&pts[b].y))
            .unwrap_or(n / 4);
        let max_y_i = (0..n)
            .max_by(|&a, &b| pts[a].y.total_cmp(&pts[b].y))
            .unwrap_or((3 * n) / 4);
        let mut fallback = vec![
            make_x_anchor(min_x_i),
            make_x_anchor(max_x_i),
            make_y_anchor(min_y_i),
            make_y_anchor(max_y_i),
        ];
        fallback.sort_by_key(|a| a.idx);
        fallback.dedup_by_key(|a| a.idx);
        if fallback.len() >= 4 {
            anchors = fallback;
        } else {
            anchors = (0..4)
                .map(|q| {
                    let idx = (q * n) / 4;
                    SmoothAnchor {
                        idx,
                        kind: AnchorKind::Free,
                        tangent: tangents[idx],
                        out_tangent: tangents[idx],
                    }
                })
                .collect();
        }
    }

    // Reconcile surviving anchor kinds and tangents with actual neighbor chords after coalescing
    // so a merged V-crotch or bay apex never keeps a stale backward-pointing tangent.
    if anchors.len() >= 3 {
        let len = anchors.len();
        for i in 0..len {
            if anchors[i].kind == AnchorKind::Corner {
                continue;
            }
            let prev_a = anchors[(i + len - 1) % len];
            let next_a = anchors[(i + 1) % len];
            let idx = anchors[i].idx;
            let back_steps = ((idx + n - prev_a.idx) % n).max(1);
            let fwd_steps = ((next_a.idx + n - idx) % n).max(1);
            let probe_back = (back_steps / 3).clamp(1, 8.min(back_steps));
            let probe_fwd = (fwd_steps / 3).clamp(1, 8.min(fwd_steps));
            let p = pts[idx];
            let p_in = pts[(idx + n - probe_back) % n];
            let p_out = pts[(idx + probe_fwd) % n];
            let p_prev_anchor = pts[prev_a.idx];
            let p_next_anchor = pts[next_a.idx];
            let v_in = p - p_in;
            let v_out = p_out - p;
            let u_in = if v_in.hypot() > 1e-6 {
                v_in / v_in.hypot()
            } else {
                tangents[idx]
            };
            let u_out = if v_out.hypot() > 1e-6 {
                v_out / v_out.hypot()
            } else {
                tangents[idx]
            };
            let chord_across = p_next_anchor - p_prev_anchor;
            let bis_raw = u_in + u_out;
            let bis = if bis_raw.hypot() > 0.25 {
                bis_raw / bis_raw.hypot()
            } else if chord_across.hypot() > 1e-6 {
                chord_across / chord_across.hypot()
            } else {
                u_out
            };

            let dy_in = p.y - p_prev_anchor.y;
            let dy_out = p_next_anchor.y - p.y;
            let dx_in = p.x - p_prev_anchor.x;
            let dx_out = p_next_anchor.x - p.x;

            match anchors[i].kind {
                AnchorKind::ExtremumX => {
                    let mono_y = dy_in * dy_out > 0.0 && v_in.y * v_out.y >= -1e-6;
                    let sy = if dy_out.abs() >= 1e-6 {
                        dy_out.signum()
                    } else {
                        bis.y.signum()
                    };
                    let axis = kurbo::Vec2::new(0.0, if sy == 0.0 { 1.0 } else { sy });
                    if mono_y && angle_between_deg(bis, axis) <= 42.0 {
                        anchors[i].tangent = axis;
                    } else if dx_in * dx_out > 0.0 {
                        let sx = dx_out.signum();
                        let h_axis = kurbo::Vec2::new(if sx == 0.0 { 1.0 } else { sx }, 0.0);
                        if angle_between_deg(bis, h_axis) <= 42.0 {
                            anchors[i].kind = AnchorKind::ExtremumY;
                            anchors[i].tangent = h_axis;
                        } else {
                            anchors[i].kind = AnchorKind::Free;
                            anchors[i].tangent = bis;
                        }
                    } else {
                        anchors[i].kind = AnchorKind::Free;
                        anchors[i].tangent = bis;
                    }
                    anchors[i].out_tangent = anchors[i].tangent;
                }
                AnchorKind::ExtremumY => {
                    let mono_x = dx_in * dx_out > 0.0 && v_in.x * v_out.x >= -1e-6;
                    let sx = if dx_out.abs() >= 1e-6 {
                        dx_out.signum()
                    } else {
                        bis.x.signum()
                    };
                    let axis = kurbo::Vec2::new(if sx == 0.0 { 1.0 } else { sx }, 0.0);
                    if mono_x && angle_between_deg(bis, axis) <= 42.0 {
                        anchors[i].tangent = axis;
                    } else if dy_in * dy_out > 0.0 {
                        let sy = dy_out.signum();
                        let v_axis = kurbo::Vec2::new(0.0, if sy == 0.0 { 1.0 } else { sy });
                        if angle_between_deg(bis, v_axis) <= 42.0 {
                            anchors[i].kind = AnchorKind::ExtremumX;
                            anchors[i].tangent = v_axis;
                        } else {
                            anchors[i].kind = AnchorKind::Free;
                            anchors[i].tangent = bis;
                        }
                    } else {
                        anchors[i].kind = AnchorKind::Free;
                        anchors[i].tangent = bis;
                    }
                    anchors[i].out_tangent = anchors[i].tangent;
                }
                AnchorKind::Free => {
                    if anchors[i].tangent.dot(bis) < 0.35
                        || anchors[i].tangent.dot(u_out) < -0.25
                        || anchors[i].tangent.dot(u_in) < -0.25
                    {
                        anchors[i].tangent = bis;
                    }
                    if chord_across.hypot() > 1e-6 && anchors[i].tangent.dot(chord_across) <= 0.0 {
                        anchors[i].tangent = chord_across / chord_across.hypot();
                    }
                    anchors[i].out_tangent = anchors[i].tangent;
                }
                AnchorKind::Corner => {}
            }
        }
    }

    anchors
}

fn eval_single_cubic_fit(
    p_a: kurbo::Point,
    t_a: kurbo::Vec2,
    p_b: kurbo::Point,
    t_b: kurbo::Vec2,
    kind_a: AnchorKind,
    kind_b: AnchorKind,
    span_pts: &[kurbo::Point],
    span_bbox: (f64, f64, f64, f64),
    alpha: f64,
    beta: f64,
) -> (f64, f64, bool) {
    use kurbo::{CubicBez, ParamCurve as _, Shape as _};

    let c = CubicBez::new(p_a, p_a + t_a * alpha, p_b - t_b * beta, p_b);
    let mut c_poly = [kurbo::Point::ZERO; 18];
    for (k, slot) in c_poly.iter_mut().enumerate() {
        *slot = c.eval(k as f64 / 17.0);
    }
    let m = span_pts.len();
    let step = (m / 32).max(1);
    let mut max_d = 0.0_f64;
    let mut sum_s_sq = 0.0_f64;
    let mut count_s = 0_usize;
    let mut idx = 0_usize;
    while idx < m {
        let d = point_to_polyline_dist(span_pts[idx], &c_poly, false);
        max_d = max_d.max(d);
        sum_s_sq += d * d;
        count_s += 1;
        idx += step;
    }
    let mut sum_c_sq = 0.0_f64;
    for &pt in &c_poly[1..17] {
        let d = point_to_polyline_dist(pt, span_pts, false);
        max_d = max_d.max(d);
        sum_c_sq += d * d;
    }
    let rms = ((sum_s_sq / count_s.max(1) as f64) * 0.5 + (sum_c_sq / 16.0) * 0.5).sqrt();
    let ratio = alpha.max(beta) / alpha.min(beta).max(1e-6);
    let excess_ratio = (ratio - 2.5).max(0.0);

    let bb = c.bounding_box();
    let (sx0, sy0, sx1, sy1) = span_bbox;
    let mut protrudes = false;
    let mut protr_pen = 0.0_f64;
    if kind_a == AnchorKind::ExtremumX || kind_b == AnchorKind::ExtremumX {
        let over_x = (sx0 - bb.x0).max(0.0).max((bb.x1 - sx1).max(0.0));
        if over_x > 1.5 {
            protrudes = true;
            protr_pen += over_x * 4.0;
        }
    }
    if kind_a == AnchorKind::ExtremumY || kind_b == AnchorKind::ExtremumY {
        let over_y = (sy0 - bb.y0).max(0.0).max((bb.y1 - sy1).max(0.0));
        if over_y > 1.5 {
            protrudes = true;
            protr_pen += over_y * 4.0;
        }
    }
    let score = max_d + 0.35 * rms + 0.4 * excess_ratio * excess_ratio + protr_pen;
    (score, max_d, protrudes)
}

fn fit_single_cubic_span(
    a: SmoothAnchor,
    b: SmoothAnchor,
    span_pts: &[kurbo::Point],
    span_tangents: &[kurbo::Vec2],
    fine_step: f64,
    single_tol: f64,
    straight_tol: f64,
) -> Option<CubicSeg> {
    let m = span_pts.len();
    if m < 2 {
        return None;
    }
    let p_a = span_pts[0];
    let p_b = span_pts[m - 1];
    let chord_vec = p_b - p_a;
    let chord = chord_vec.hypot();
    if chord < 4.0 {
        return None;
    }

    // Straight-corridor fast path: consolidate straight vertical stems, inner counter walls,
    // and flat baselines into 1 single clean 2-point cubic segment (handles at 1/3 and 2/3).
    if chord >= 48.0 {
        let chord_dir = chord_vec / chord;
        let mut prev_proj = 0.0_f64;
        let mut mono = true;
        let mut max_perp = 0.0_f64;
        for &pt in &span_pts[1..m - 1] {
            let rel = pt - p_a;
            let proj = rel.dot(chord_dir);
            if proj < prev_proj - 4.0 || proj < -4.0 || proj > chord + 4.0 {
                mono = false;
                break;
            }
            prev_proj = prev_proj.max(proj);
            max_perp = max_perp.max(cross2(rel, chord_dir).abs());
        }
        let a_ok =
            a.kind == AnchorKind::Corner || angle_between_deg(a.out_tangent, chord_dir) <= 12.0;
        let b_ok = b.kind == AnchorKind::Corner || angle_between_deg(b.tangent, chord_dir) <= 12.0;
        if mono && max_perp <= straight_tol && a_ok && b_ok {
            let u_a = if a.kind == AnchorKind::Corner {
                snap_unit_tangent_hv(chord_dir, 3.5)
            } else {
                a.out_tangent
            };
            let u_b = if b.kind == AnchorKind::Corner {
                snap_unit_tangent_hv(chord_dir, 3.5)
            } else {
                b.tangent
            };
            let third = (chord / 3.0).max(fine_step);
            let seg = CubicSeg {
                p0: p_a,
                h1: p_a + u_a * third,
                h2: p_b - u_b * third,
                p3: p_b,
                start_smooth: a.kind != AnchorKind::Corner,
                is_line: false,
            };
            if !cubic_seg_has_intra_loop(&seg) && !cubic_seg_violates_magic_triangle(&seg) {
                return Some(seg);
            }
        }
    }

    let t_start = a.out_tangent;
    let t_end = b.tangent;

    // Measure single-sign tangent winding along the span (reject > 135-degree U-turns).
    let mut pos_turn = 0.0_f64;
    let mut neg_turn = 0.0_f64;
    let mut prev_t = t_start;
    for &t in span_tangents.iter().skip(1) {
        let cross = prev_t.x * t.y - prev_t.y * t.x;
        let dot = prev_t.dot(t);
        let ang = cross.atan2(dot).to_degrees();
        if ang > 0.0 {
            pos_turn += ang;
        } else {
            neg_turn += -ang;
        }
        prev_t = t;
    }
    let end_cross = prev_t.x * t_end.y - prev_t.y * t_end.x;
    let end_ang = end_cross.atan2(prev_t.dot(t_end)).to_degrees();
    if end_ang > 0.0 {
        pos_turn += end_ang;
    } else {
        neg_turn += -end_ang;
    }
    if pos_turn.max(neg_turn) > 135.0 {
        return None;
    }

    let mut cum = Vec::with_capacity(m);
    cum.push(0.0_f64);
    for k in 0..m - 1 {
        cum.push(cum[k] + span_pts[k].distance(span_pts[k + 1]));
    }
    let arc_len = cum[m - 1].max(chord);
    let min_h = (0.18 * chord).max(fine_step);
    let max_h = (0.80 * arc_len).max(min_h + fine_step);

    // Arc-length parameterized least-squares initial guess for (alpha, beta).
    let t0 = t_start;
    let t1 = -t_end;
    let (mut a00, mut a01, mut a11, mut rhs0, mut rhs1) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for k in 1..m - 1 {
        let u = cum[k] / arc_len;
        let v = 1.0 - u;
        let b0 = v * v * v + 3.0 * v * v * u;
        let b3 = 3.0 * v * u * u + u * u * u;
        let base = kurbo::Point::new(b0 * p_a.x + b3 * p_b.x, b0 * p_a.y + b3 * p_b.y);
        let diff = span_pts[k] - base;
        let e1 = t0 * (3.0 * v * v * u);
        let e2 = t1 * (3.0 * v * u * u);
        a00 += e1.dot(e1);
        a01 += e1.dot(e2);
        a11 += e2.dot(e2);
        rhs0 += e1.dot(diff);
        rhs1 += e2.dot(diff);
    }
    let det = a00 * a11 - a01 * a01;
    let (mut alpha, mut beta) = if det.abs() >= 1e-9 {
        let al = (a11 * rhs0 - a01 * rhs1) / det;
        let be = (a00 * rhs1 - a01 * rhs0) / det;
        if al.is_finite() && be.is_finite() {
            (al.clamp(min_h, max_h), be.clamp(min_h, max_h))
        } else {
            (
                (arc_len / 3.0).clamp(min_h, max_h),
                (arc_len / 3.0).clamp(min_h, max_h),
            )
        }
    } else {
        (
            (arc_len / 3.0).clamp(min_h, max_h),
            (arc_len / 3.0).clamp(min_h, max_h),
        )
    };

    let span_bbox = polygon_bbox(span_pts);
    let (mut best_score, mut best_max, mut best_protr) = eval_single_cubic_fit(
        p_a, t_start, p_b, t_end, a.kind, b.kind, span_pts, span_bbox, alpha, beta,
    );

    // 2D coordinate/pattern search refining (alpha, beta).
    for &step in &[16.0_f64, 8.0, 4.0, 2.0] {
        for _ in 0..3 {
            let mut improved = false;
            for &(da, db) in &[
                (step, 0.0),
                (-step, 0.0),
                (0.0, step),
                (0.0, -step),
                (step, step),
                (-step, -step),
                (step, -step),
                (-step, step),
            ] {
                let ca = (alpha + da).clamp(min_h, max_h);
                let cb = (beta + db).clamp(min_h, max_h);
                let (sc, md, pr) = eval_single_cubic_fit(
                    p_a, t_start, p_b, t_end, a.kind, b.kind, span_pts, span_bbox, ca, cb,
                );
                if sc + 1e-6 < best_score {
                    alpha = ca;
                    beta = cb;
                    best_score = sc;
                    best_max = md;
                    best_protr = pr;
                    improved = true;
                }
            }
            if !improved {
                break;
            }
        }
    }

    if best_max <= single_tol && !best_protr {
        let seg = CubicSeg {
            p0: p_a,
            h1: p_a + t_start * alpha,
            h2: p_b - t_end * beta,
            p3: p_b,
            start_smooth: a.kind != AnchorKind::Corner,
            is_line: false,
        };
        if !cubic_seg_has_intra_loop(&seg) && !cubic_seg_violates_magic_triangle(&seg) {
            return Some(seg);
        }
    }
    None
}

fn fit_span_with_kurbo_simplify(
    a: SmoothAnchor,
    b: SmoothAnchor,
    span_pts: &[kurbo::Point],
    span_tangents: &[kurbo::Vec2],
    contour_perim: f64,
    fine_step: f64,
    sub_tol: f64,
) -> Vec<(CubicSeg, AnchorKind)> {
    use kurbo::simplify::{SimplifyOptLevel, SimplifyOptions, simplify_bezpath};
    use kurbo::{BezPath, PathEl, QuadBez};

    let m = span_pts.len();
    let p_a = span_pts[0];
    let p_b = span_pts[m - 1];
    let stride = ((m - 1) / 14).max(1);
    let mut dec_idx: Vec<usize> = (0..m - 1).step_by(stride).collect();
    if *dec_idx.last().unwrap_or(&0) != m - 1 {
        dec_idx.push(m - 1);
    }
    let dm = dec_idx.len();
    let mut hermite = BezPath::new();
    hermite.move_to(p_a);
    for w in 0..dm - 1 {
        let i0 = dec_idx[w];
        let i1 = dec_idx[w + 1];
        let q0 = span_pts[i0];
        let q1 = span_pts[i1];
        let d = q0.distance(q1);
        let t0 = if w == 0 {
            a.out_tangent
        } else {
            span_tangents[i0]
        };
        let t1 = if w + 1 == dm - 1 {
            b.tangent
        } else {
            span_tangents[i1]
        };
        hermite.curve_to(q0 + t0 * (d / 3.0), q1 - t1 * (d / 3.0), q1);
    }

    let opts = SimplifyOptions::default().opt_level(SimplifyOptLevel::Subdivide);
    let simplified = simplify_bezpath(hermite, sub_tol, &opts);

    let mut segs: Vec<CubicSeg> = Vec::new();
    let mut cur = p_a;
    for el in simplified.elements() {
        match *el {
            PathEl::MoveTo(pt) => cur = pt,
            PathEl::LineTo(pt) => {
                if cur.distance(pt) > 1e-6 {
                    segs.push(CubicSeg {
                        p0: cur,
                        h1: cur.lerp(pt, 1.0 / 3.0),
                        h2: cur.lerp(pt, 2.0 / 3.0),
                        p3: pt,
                        start_smooth: true,
                        is_line: false,
                    });
                    cur = pt;
                }
            }
            PathEl::QuadTo(c1, pt) => {
                let raised = QuadBez::new(cur, c1, pt).raise();
                segs.push(CubicSeg {
                    p0: raised.p0,
                    h1: raised.p1,
                    h2: raised.p2,
                    p3: raised.p3,
                    start_smooth: true,
                    is_line: false,
                });
                cur = pt;
            }
            PathEl::CurveTo(h1, h2, pt) => {
                segs.push(CubicSeg {
                    p0: cur,
                    h1,
                    h2,
                    p3: pt,
                    start_smooth: true,
                    is_line: false,
                });
                cur = pt;
            }
            PathEl::ClosePath => {}
        }
    }
    if segs.is_empty() {
        let chord = p_a.distance(p_b).max(fine_step * 3.0);
        let h_len = (chord / 3.0).max(fine_step);
        segs.push(CubicSeg {
            p0: p_a,
            h1: p_a + a.out_tangent * h_len,
            h2: p_b - b.tangent * h_len,
            p3: p_b,
            start_smooth: a.kind != AnchorKind::Corner,
            is_line: false,
        });
    }

    // Restore exact endpoint positions and anchor tangents without shooting backward on tight hairpins.
    let first = &mut segs[0];
    first.p0 = p_a;
    first.start_smooth = a.kind != AnchorKind::Corner;
    let c0 = first.p0.distance(first.p3).max(fine_step);
    let min_l0 = if (first.p3 - p_a).dot(a.out_tangent) > 0.12 * c0 {
        (0.16 * c0).max(fine_step)
    } else {
        fine_step
    };
    let max_l0 = if (first.p3 - p_a).dot(a.out_tangent) > 0.0 {
        (0.80 * c0).max(fine_step * 2.0)
    } else {
        (0.12 * c0).clamp(fine_step, 8.0)
    };
    let l0 = ((first.h1 - p_a).dot(a.out_tangent)).clamp(min_l0, max_l0.max(min_l0));
    first.h1 = p_a + a.out_tangent * l0;

    let last_idx = segs.len() - 1;
    let last = &mut segs[last_idx];
    last.p3 = p_b;
    let cl = last.p0.distance(last.p3).max(fine_step);
    let min_ll = if (p_b - last.p0).dot(b.tangent) > 0.12 * cl {
        (0.16 * cl).max(fine_step)
    } else {
        fine_step
    };
    let max_ll = if (p_b - last.p0).dot(b.tangent) > 0.0 {
        (0.80 * cl).max(fine_step * 2.0)
    } else {
        (0.12 * cl).clamp(fine_step, 8.0)
    };
    let ll = ((p_b - last.h2).dot(b.tangent)).clamp(min_ll, max_ll.max(min_ll));
    last.h2 = p_b - b.tangent * ll;

    // Smooth internal junctions between simplified sub-cubics with forward-chord guard.
    for i in 1..segs.len() {
        let p = segs[i].p0;
        let d_in = incoming_tangent(&segs[i - 1]);
        let d_out = outgoing_tangent(&segs[i]);
        let l_in = (p - segs[i - 1].h2).hypot().max(fine_step);
        let l_out = (segs[i].h1 - p).hypot().max(fine_step);
        let u_in = if d_in.hypot() > 1e-6 {
            d_in / d_in.hypot()
        } else {
            kurbo::Vec2::new(1.0, 0.0)
        };
        let u_out = if d_out.hypot() > 1e-6 {
            d_out / d_out.hypot()
        } else {
            u_in
        };
        let sum = u_in + u_out;
        let mut dir = if sum.hypot() > 1e-6 {
            sum / sum.hypot()
        } else {
            u_out
        };
        let across = segs[i].p3 - segs[i - 1].p0;
        if across.hypot() > 1e-6 && dir.dot(across) <= 0.0 {
            dir = across / across.hypot();
        }
        let max_in = (0.70 * segs[i - 1].p0.distance(p)).max(fine_step);
        let max_out = (0.70 * p.distance(segs[i].p3)).max(fine_step);
        segs[i - 1].h2 = p - dir * l_in.min(max_in);
        segs[i].h1 = p + dir * l_out.min(max_out);
    }

    // Merge any short sub-chord `< 22.0 u` on large contours (`perim >= 120 u`).
    if contour_perim >= 120.0 {
        while segs.len() > 1 {
            let short_pos = segs
                .iter()
                .enumerate()
                .filter(|(_, s)| s.p0.distance(s.p3) < 22.0)
                .min_by(|(_, a), (_, b)| a.p0.distance(a.p3).total_cmp(&b.p0.distance(b.p3)))
                .map(|(idx, _)| idx);
            let Some(pos) = short_pos else {
                break;
            };
            let merge_left = if pos == 0 {
                false
            } else if pos + 1 == segs.len() {
                true
            } else {
                segs[pos - 1].p0.distance(segs[pos - 1].p3)
                    <= segs[pos + 1].p0.distance(segs[pos + 1].p3)
            };
            let merge_idx = if merge_left { pos - 1 } else { pos };
            let mut merged = fit_merged_cubic(&segs[merge_idx], &segs[merge_idx + 1])
                .map(|(m, _)| m)
                .unwrap_or(CubicSeg {
                    p0: segs[merge_idx].p0,
                    h1: segs[merge_idx].h1,
                    h2: segs[merge_idx + 1].h2,
                    p3: segs[merge_idx + 1].p3,
                    start_smooth: segs[merge_idx].start_smooth,
                    is_line: false,
                });
            if cubic_seg_has_intra_loop(&merged) || cubic_seg_violates_magic_triangle(&merged) {
                let c_len = merged.p0.distance(merged.p3).max(fine_step * 3.0);
                let t0 = outgoing_tangent(&segs[merge_idx]);
                let t1 = incoming_tangent(&segs[merge_idx + 1]);
                let u0 = if t0.hypot() > 1e-6 && t0.dot(merged.p3 - merged.p0) > 0.0 {
                    t0 / t0.hypot()
                } else {
                    (merged.p3 - merged.p0) / c_len
                };
                let u1 = if t1.hypot() > 1e-6 && t1.dot(merged.p3 - merged.p0) > 0.0 {
                    t1 / t1.hypot()
                } else {
                    (merged.p3 - merged.p0) / c_len
                };
                merged.h1 = merged.p0 + u0 * (c_len / 3.0);
                merged.h2 = merged.p3 - u1 * (c_len / 3.0);
            }
            segs[merge_idx] = merged;
            segs.remove(merge_idx + 1);
        }
    }

    // Ensure every sub-cubic handle length is `>= (0.16 * chord).max(fine_step)` and non-crossing.
    for seg in &mut segs {
        let chord_v = seg.p3 - seg.p0;
        let chord = chord_v.hypot();
        let min_h = (0.16 * chord).max(fine_step);
        let v1 = seg.h1 - seg.p0;
        let l1 = v1.hypot();
        if l1 < min_h {
            let dir = if l1 > 1e-6 {
                v1 / l1
            } else if chord > 1e-6 {
                chord_v / chord
            } else {
                kurbo::Vec2::new(1.0, 0.0)
            };
            seg.h1 = seg.p0 + dir * min_h;
        }
        let v2 = seg.p3 - seg.h2;
        let l2 = v2.hypot();
        if l2 < min_h {
            let dir = if l2 > 1e-6 {
                v2 / l2
            } else if chord > 1e-6 {
                chord_v / chord
            } else {
                kurbo::Vec2::new(1.0, 0.0)
            };
            seg.h2 = seg.p3 - dir * min_h;
        }
        if cubic_seg_has_intra_loop(seg) || cubic_seg_violates_magic_triangle(seg) {
            let c_len = chord.max(fine_step * 3.0);
            let h1_dir = seg.h1 - seg.p0;
            let h2_dir = seg.p3 - seg.h2;
            let u1 = if h1_dir.hypot() > 1e-6 && h1_dir.dot(chord_v) > 0.0 {
                h1_dir / h1_dir.hypot()
            } else if chord > 1e-6 {
                chord_v / chord
            } else {
                kurbo::Vec2::new(1.0, 0.0)
            };
            let u2 = if h2_dir.hypot() > 1e-6 && h2_dir.dot(chord_v) > 0.0 {
                h2_dir / h2_dir.hypot()
            } else if chord > 1e-6 {
                chord_v / chord
            } else {
                kurbo::Vec2::new(1.0, 0.0)
            };
            let cap = (c_len * 0.33).max(min_h);
            seg.h1 = seg.p0 + u1 * cap;
            seg.h2 = seg.p3 - u2 * cap;
        }
    }

    segs.into_iter()
        .enumerate()
        .map(|(i, s)| (s, if i == 0 { a.kind } else { AnchorKind::Free }))
        .collect()
}

fn cubic_handles_self_cross(
    p0: kurbo::Point,
    h1: kurbo::Point,
    h2: kurbo::Point,
    p3: kurbo::Point,
) -> bool {
    let cross2 = |a: kurbo::Vec2, b: kurbo::Vec2| -> f64 { a.x * b.y - a.y * b.x };
    let r = h1 - p0;
    let s = p3 - h2;
    let denom = cross2(r, s);
    if denom.abs() > 1e-9 {
        let qmp = h2 - p0;
        let t = cross2(qmp, s) / denom;
        let u = cross2(qmp, r) / denom;
        if t > 0.02 && t < 0.98 && u > 0.02 && u < 0.98 {
            return true;
        }
    }
    false
}

fn seg_error_against_slice(seg: &CubicSeg, ref_slice: &[kurbo::Point]) -> (f64, f64) {
    use kurbo::{CubicBez, ParamCurve as _};

    if ref_slice.is_empty() {
        return (0.0, 0.0);
    }
    let bez = CubicBez::new(seg.p0, seg.h1, seg.h2, seg.p3);
    let mut bez_poly = [kurbo::Point::ZERO; 15];
    for (k, slot) in bez_poly.iter_mut().enumerate() {
        *slot = bez.eval(k as f64 / 14.0);
    }
    let mut max_d = 0.0_f64;
    let mut sum_c_sq = 0.0_f64;
    for &pt in &bez_poly[1..14] {
        let d = point_to_polyline_dist(pt, ref_slice, false);
        max_d = max_d.max(d);
        sum_c_sq += d * d;
    }
    let m = ref_slice.len();
    let step = (m / 16).max(1);
    let mut sum_r_sq = 0.0_f64;
    let mut count_r = 0_usize;
    let mut idx = 0_usize;
    while idx < m {
        let d = point_to_polyline_dist(ref_slice[idx], &bez_poly, false);
        max_d = max_d.max(d);
        sum_r_sq += d * d;
        count_r += 1;
        idx += step;
    }
    let rms = ((sum_c_sq / 13.0) * 0.5 + (sum_r_sq / count_r.max(1) as f64) * 0.5).sqrt();
    (rms, max_d)
}

fn extract_cyclic_ref_slices(
    segs: &[CubicSeg],
    ref_poly: &[kurbo::Point],
) -> (Vec<Vec<kurbo::Point>>, Vec<f64>) {
    let m = ref_poly.len();
    let n = segs.len();
    if m < 3 || n == 0 {
        return (vec![Vec::new(); n], vec![0.0; n]);
    }
    let mut cum = vec![0.0_f64; m + 1];
    for i in 0..m {
        cum[i + 1] = cum[i] + ref_poly[i].distance(ref_poly[(i + 1) % m]);
    }
    let perim = cum[m].max(1.0);
    let mut node_ref_idx = Vec::with_capacity(n);

    let ref_tangent = |idx: usize| -> kurbo::Vec2 {
        let v = ref_poly[(idx + 1) % m] - ref_poly[(idx + m - 1) % m];
        let l = v.hypot();
        if l > 1e-9 { v / l } else { kurbo::Vec2::ZERO }
    };

    // Find closest vertex on `ref_poly` to `segs[0].p0` with matching travel direction so thin
    // stems never jump onto the opposite stroke wall, then advance monotonically around the ring.
    let seg_dir = |seg: &CubicSeg| -> kurbo::Vec2 {
        let v = outgoing_tangent(seg);
        let l = v.hypot();
        if l > 1e-9 { v / l } else { kurbo::Vec2::ZERO }
    };
    let dir0 = seg_dir(&segs[0]);
    let start_idx = (0..m)
        .filter(|&idx| dir0 == kurbo::Vec2::ZERO || ref_tangent(idx).dot(dir0) >= -0.25)
        .min_by(|&a, &b| {
            ref_poly[a]
                .distance_squared(segs[0].p0)
                .total_cmp(&ref_poly[b].distance_squared(segs[0].p0))
        })
        .unwrap_or_else(|| {
            (0..m)
                .min_by(|&a, &b| {
                    ref_poly[a]
                        .distance_squared(segs[0].p0)
                        .total_cmp(&ref_poly[b].distance_squared(segs[0].p0))
                })
                .unwrap_or(0)
        });
    node_ref_idx.push(start_idx);
    let mut prev_offset = 0_usize;
    for seg in segs.iter().skip(1) {
        let dir = seg_dir(seg);
        let mut best_off = prev_offset;
        let mut best_d2 = f64::INFINITY;
        let mut found_aligned = false;
        for off in prev_offset..m {
            let idx = (start_idx + off) % m;
            if dir != kurbo::Vec2::ZERO && ref_tangent(idx).dot(dir) < -0.25 {
                continue;
            }
            let d2 = ref_poly[idx].distance_squared(seg.p0);
            if d2 < best_d2 {
                best_d2 = d2;
                best_off = off;
                found_aligned = true;
            }
        }
        if !found_aligned {
            for off in prev_offset..m {
                let idx = (start_idx + off) % m;
                let d2 = ref_poly[idx].distance_squared(seg.p0);
                if d2 < best_d2 {
                    best_d2 = d2;
                    best_off = off;
                }
            }
        }
        prev_offset = best_off;
        node_ref_idx.push((start_idx + best_off) % m);
    }

    let mut slices = Vec::with_capacity(n);
    let mut arcs = Vec::with_capacity(n);
    for i in 0..n {
        let a = node_ref_idx[i];
        let b = node_ref_idx[(i + 1) % n];
        let steps = if b >= a { b - a } else { m - a + b };
        let mut slice = Vec::with_capacity(steps + 1);
        let mut arc = 0.0_f64;
        if steps == 0 {
            slice.push(segs[i].p0);
            slice.push(segs[i].p3);
            arc = segs[i].p0.distance(segs[i].p3);
        } else {
            for s in 0..=steps {
                let pt = ref_poly[(a + s) % m];
                if let Some(&prev) = slice.last() {
                    arc += prev.distance(pt);
                }
                slice.push(pt);
            }
        }
        arcs.push(arc.min(perim));
        slices.push(slice);
    }
    (slices, arcs)
}

fn relax_smooth_contour_on_grid(
    contour: &DrawingContour,
    anchor_kinds_in: &[AnchorKind],
    ref_poly: &[kurbo::Point],
    fine_step: f64,
    metric_y_clamp: (Option<f64>, Option<f64>),
    profile: TraceProfile,
) -> DrawingContour {
    use crate::outline::curve_ops::{curvature_end, curvature_start};
    use kurbo::{Point, Vec2};

    let Some(mut segs) = contour_to_cubic_ring(contour) else {
        return contour.clone();
    };
    if segs.len() < 2 {
        return contour.clone();
    }
    let mut kinds: Vec<AnchorKind> = if anchor_kinds_in.len() == segs.len() {
        anchor_kinds_in.to_vec()
    } else {
        vec![AnchorKind::Free; segs.len()]
    };

    let gcd_i32 = |mut a: i32, mut b: i32| -> i32 {
        a = a.abs();
        b = b.abs();
        while b != 0 {
            let t = a % b;
            a = b;
            b = t;
        }
        a
    };

    let (raw_rx0, raw_ry0, raw_rx1, raw_ry1) = if ref_poly.is_empty() {
        polygon_bbox(&segs.iter().map(|s| s.p0).collect::<Vec<_>>())
    } else {
        polygon_bbox(ref_poly)
    };
    let box_x0 = quantize_scalar(raw_rx0, fine_step);
    let box_x1 = quantize_scalar(raw_rx1, fine_step);
    let box_y0 = metric_y_clamp
        .0
        .unwrap_or_else(|| quantize_scalar(raw_ry0, fine_step));
    let box_y1 = metric_y_clamp
        .1
        .unwrap_or_else(|| quantize_scalar(raw_ry1, fine_step));

    // 1. Snap on-curve points onto `fine_step`, clamping to `ref_poly` bounds and metric bands.
    let n0 = segs.len();
    for i in 0..n0 {
        let prev = (i + n0 - 1) % n0;
        let old_p = segs[i].p0;
        let mut new_p = quantize_point(old_p, fine_step);
        new_p.x = new_p.x.clamp(box_x0, box_x1);
        new_p.y = new_p.y.clamp(box_y0, box_y1);
        if let Some(lo) = metric_y_clamp.0
            && (new_p.y - lo).abs() <= fine_step
        {
            new_p.y = lo;
        }
        if let Some(hi) = metric_y_clamp.1
            && (new_p.y - hi).abs() <= fine_step
        {
            new_p.y = hi;
        }
        let dp = new_p - old_p;
        segs[i].p0 = new_p;
        segs[prev].p3 = new_p;
        segs[i].h1 += dp;
        segs[prev].h2 += dp;
        segs[i].start_smooth = kinds[i] != AnchorKind::Corner;
        segs[i].is_line = false;
    }

    // 2. Collapse any bunched smooth micro-chords created by grid rounding (preserving Corner
    //    nodes), then merge redundant `Free` nodes and shallow flat-floor/wall extrema ripples
    //    when one cubic fits within `econ_tol`.
    let (bx0, by0, bx1, by1) = polygon_bbox(&segs.iter().map(|s| s.p0).collect::<Vec<_>>());
    let bbox_max = (bx1 - bx0).max(by1 - by0);
    let min_chord = if bbox_max >= 80.0 { 23.0 } else { 15.5 };
    while segs.len() > 4 {
        let len = segs.len();
        let short_pos = (0..len)
            .filter(|&i| {
                let next = (i + 1) % len;
                let d = segs[i].p0.distance(segs[i].p3);
                if kinds[i] == AnchorKind::Corner || kinds[next] == AnchorKind::Corner {
                    d < 4.0
                } else {
                    d < min_chord
                }
            })
            .min_by(|&a, &b| {
                segs[a]
                    .p0
                    .distance(segs[a].p3)
                    .total_cmp(&segs[b].p0.distance(segs[b].p3))
            });
        let Some(curr) = short_pos else {
            break;
        };
        let next = (curr + 1) % len;
        let merged = fit_merged_cubic(&segs[curr], &segs[next])
            .map(|(m, _)| m)
            .unwrap_or(CubicSeg {
                p0: segs[curr].p0,
                h1: segs[curr].h1,
                h2: segs[next].h2,
                p3: segs[next].p3,
                start_smooth: segs[curr].start_smooth,
                is_line: false,
            });
        if curr < next {
            segs[curr] = merged;
            segs.remove(next);
            kinds.remove(next);
        } else {
            segs[curr] = merged;
            segs.remove(0);
            kinds.remove(0);
        }
    }

    let econ_tol = if matches!(profile, TraceProfile::Clean) {
        4.5
    } else {
        9.0
    };
    let merge_straight_tol = if matches!(profile, TraceProfile::Clean) {
        6.2
    } else {
        7.5
    };
    while segs.len() > 4 {
        let len = segs.len();
        let (tmp_slices, _) = extract_cyclic_ref_slices(&segs, ref_poly);
        let mut best_merge: Option<(usize, CubicSeg, f64)> = None;
        for curr in 0..len {
            if kinds[curr] == AnchorKind::Corner {
                continue;
            }
            let prev = (curr + len - 1) % len;
            let next = (curr + 1) % len;
            let p_prev = segs[prev].p0;
            let p = segs[curr].p0;
            let p_next = segs[curr].p3;

            let across = p_next - p_prev;
            let across_len = across.hypot();
            let on_straight_wall = across_len >= 48.0 && {
                let dir = across / across_len;
                let rel = p - p_prev;
                let proj = rel.dot(dir);
                let perp = cross2(rel, dir).abs();
                let t_in = incoming_tangent(&segs[prev]);
                let t_out = outgoing_tangent(&segs[curr]);
                proj > 12.0
                    && proj < across_len - 12.0
                    && perp <= merge_straight_tol
                    && angle_between_deg(t_in, dir) <= 18.0
                    && angle_between_deg(t_out, dir) <= 18.0
            };

            let flat_y_ripple = kinds[curr] == AnchorKind::ExtremumY
                && ((kinds[prev] == AnchorKind::ExtremumY && (p.y - p_prev.y).abs() <= 8.5)
                    || (kinds[next] == AnchorKind::ExtremumY && (p.y - p_next.y).abs() <= 8.5));
            let flat_x_ripple = kinds[curr] == AnchorKind::ExtremumX
                && ((kinds[prev] == AnchorKind::ExtremumX && (p.x - p_prev.x).abs() <= 8.5)
                    || (kinds[next] == AnchorKind::ExtremumX && (p.x - p_next.x).abs() <= 8.5));
            if kinds[curr] != AnchorKind::Free
                && !flat_y_ripple
                && !flat_x_ripple
                && !on_straight_wall
            {
                continue;
            }
            if kinds[curr] == AnchorKind::Free
                && !on_straight_wall
                && (is_local_x_extremum(p_prev, p, p_next)
                    || is_local_y_extremum(p_prev, p, p_next))
            {
                continue;
            }
            let mut combined = tmp_slices[prev].clone();
            if tmp_slices[curr].len() > 1 {
                combined.extend_from_slice(&tmp_slices[curr][1..]);
            }
            let candidate_merged = if on_straight_wall {
                let dir = across / across_len;
                let u_a = if segs[prev].start_smooth {
                    let t0 = outgoing_tangent(&segs[prev]);
                    if t0.hypot() > 1e-6 && angle_between_deg(t0, dir) <= 14.0 {
                        t0 / t0.hypot()
                    } else {
                        snap_unit_tangent_hv(dir, 3.5)
                    }
                } else {
                    snap_unit_tangent_hv(dir, 3.5)
                };
                let u_b = if segs[next].start_smooth {
                    let t1 = incoming_tangent(&segs[curr]);
                    if t1.hypot() > 1e-6 && angle_between_deg(t1, dir) <= 14.0 {
                        t1 / t1.hypot()
                    } else {
                        snap_unit_tangent_hv(dir, 3.5)
                    }
                } else {
                    snap_unit_tangent_hv(dir, 3.5)
                };
                let third = (across_len / 3.0).max(fine_step);
                let straight = CubicSeg {
                    p0: p_prev,
                    h1: p_prev + u_a * third,
                    h2: p_next - u_b * third,
                    p3: p_next,
                    start_smooth: segs[prev].start_smooth,
                    is_line: false,
                };
                let (_, straight_ref) = seg_error_against_slice(&straight, &combined);
                if straight_ref <= merge_straight_tol {
                    Some((straight, straight_ref))
                } else {
                    fit_merged_cubic(&segs[prev], &segs[curr])
                }
            } else {
                fit_merged_cubic(&segs[prev], &segs[curr])
            };
            let Some((merged, curve_err)) = candidate_merged else {
                continue;
            };
            let effective_tol = if on_straight_wall || flat_y_ripple || flat_x_ripple {
                merge_straight_tol
            } else {
                econ_tol
            };
            if curve_err > effective_tol
                || cubic_seg_has_intra_loop(&merged)
                || cubic_seg_violates_magic_triangle(&merged)
            {
                continue;
            }
            let (_, ref_max) = seg_error_against_slice(&merged, &combined);
            if ref_max <= effective_tol && best_merge.is_none_or(|(_, _, b)| ref_max < b) {
                best_merge = Some((curr, merged, ref_max));
            }
        }
        let Some((curr, merged, _)) = best_merge else {
            break;
        };
        let prev = (curr + len - 1) % len;
        if prev < curr {
            segs[prev] = merged;
            segs.remove(curr);
            kinds.remove(curr);
        } else {
            segs[prev] = merged;
            segs.remove(0);
            kinds.remove(0);
        }
    }

    // 2b. Flat-floor/top pair centering: if two consecutive smooth H/V extrema sit on a nearly
    //     flat floor or arch (`|dy| <= 4.5 u`) flanked by segments curving away on the same side
    //     (like `eight`'s `(236,0) -> (442,0)` bottom), replace the pair with 1 centered extremum
    //     when both flanking cubics fit `ref_poly` within `econ_tol + 1.5`.
    while segs.len() > 4 {
        let len = segs.len();
        let (tmp_slices, _) = extract_cyclic_ref_slices(&segs, ref_poly);
        let mut centered: Option<(usize, CubicSeg, CubicSeg)> = None;
        for i in 0..len {
            let next = (i + 1) % len;
            let prev = (i + len - 1) % len;
            if kinds[i] == AnchorKind::Corner || kinds[next] == AnchorKind::Corner {
                continue;
            }
            if !segs[i].start_smooth || !segs[next].start_smooth {
                continue;
            }
            let p_a = segs[i].p0;
            let p_b = segs[next].p0;
            let p_prev = segs[prev].p0;
            let p_next2 = segs[next].p3;
            if p_a.distance(p_b) < 16.0 {
                continue;
            }
            let is_horiz_pair = (p_a.y - p_b.y).abs() <= 4.5
                && (p_a.y - p_prev.y) * (p_b.y - p_next2.y) > 0.0
                && (p_a.y - p_prev.y).abs() >= 18.0
                && (p_b.y - p_next2.y).abs() >= 18.0
                && (p_a.x - p_prev.x) * (p_b.x - p_a.x) > 0.0
                && (p_next2.x - p_b.x) * (p_b.x - p_a.x) > 0.0;
            if !is_horiz_pair {
                continue;
            }
            let sign_x = (p_b.x - p_a.x).signum();
            let mid_x = quantize_scalar(0.5 * (p_a.x + p_b.x), fine_step);
            let mid_y = if p_a.y < p_prev.y {
                p_a.y.min(p_b.y)
            } else {
                p_a.y.max(p_b.y)
            };
            let p_mid = Point::new(mid_x, mid_y);
            let h_tan = Vec2::new(sign_x, 0.0);

            let mut left_ref = tmp_slices[prev].clone();
            let half_mid = tmp_slices[i].len() / 2;
            if tmp_slices[i].len() > 1 {
                left_ref.extend_from_slice(&tmp_slices[i][1..=half_mid]);
            }
            let mut right_ref = if half_mid < tmp_slices[i].len() {
                tmp_slices[i][half_mid..].to_vec()
            } else {
                vec![p_mid]
            };
            if tmp_slices[next].len() > 1 {
                right_ref.extend_from_slice(&tmp_slices[next][1..]);
            }

            let t_prev = outgoing_tangent(&segs[prev]);
            let u_prev = if t_prev.hypot() > 1e-6 {
                t_prev / t_prev.hypot()
            } else {
                (p_mid - p_prev) / p_mid.distance(p_prev).max(1.0)
            };
            let t_next2 = incoming_tangent(&segs[next]);
            let u_next2 = if t_next2.hypot() > 1e-6 {
                t_next2 / t_next2.hypot()
            } else {
                (p_next2 - p_mid) / p_next2.distance(p_mid).max(1.0)
            };

            let fit_pair_half = |q0: Point,
                                 u0: Vec2,
                                 q3: Point,
                                 u3: Vec2,
                                 slice: &[Point],
                                 smooth0: bool|
             -> Option<CubicSeg> {
                let c_len = q0.distance(q3);
                if c_len < 12.0 {
                    return None;
                }
                let mut best: Option<(CubicSeg, f64)> = None;
                for &fa in &[0.35_f64, 0.50, 0.65, 0.78] {
                    for &fb in &[0.35_f64, 0.50, 0.65, 0.78] {
                        let cand = CubicSeg {
                            p0: q0,
                            h1: q0 + u0 * (c_len * fa),
                            h2: q3 - u3 * (c_len * fb),
                            p3: q3,
                            start_smooth: smooth0,
                            is_line: false,
                        };
                        if cubic_seg_has_intra_loop(&cand)
                            || cubic_seg_violates_magic_triangle(&cand)
                        {
                            continue;
                        }
                        let (_, err) = seg_error_against_slice(&cand, slice);
                        if best.is_none_or(|(_, be)| err < be) {
                            best = Some((cand, err));
                        }
                    }
                }
                best.and_then(|(s, err)| (err <= econ_tol + 1.5).then_some(s))
            };

            let Some(seg_l) = fit_pair_half(
                p_prev,
                u_prev,
                p_mid,
                h_tan,
                &left_ref,
                segs[prev].start_smooth,
            ) else {
                continue;
            };
            let Some(seg_r) = fit_pair_half(p_mid, h_tan, p_next2, u_next2, &right_ref, true)
            else {
                continue;
            };
            centered = Some((i, seg_l, seg_r));
            break;
        }
        let Some((i, seg_l, seg_r)) = centered else {
            break;
        };
        let next = (i + 1) % len;
        let prev = (i + len - 1) % len;
        segs[prev] = seg_l;
        segs[i] = seg_r;
        kinds[i] = AnchorKind::ExtremumY;
        segs.remove(next);
        kinds.remove(next);
    }

    let n = segs.len();
    let (ref_slices, ref_arcs) = extract_cyclic_ref_slices(&segs, ref_poly);
    let in_metric_y = |c: Point| -> bool {
        metric_y_clamp.0.is_none_or(|lo| c.y >= lo - 0.01)
            && metric_y_clamp.1.is_none_or(|hi| c.y <= hi + 0.01)
            && c.x >= box_x0 - 0.01
            && c.x <= box_x1 + 0.01
            && c.y >= box_y0 - 0.01
            && c.y <= box_y1 + 0.01
    };

    // 3. Lock discrete tangent step vectors `in_step_vecs[i]` and `out_step_vecs[i]` on the grid:
    //    smooth nodes share one vector for exact `0.000°` G1 collinearity; `Corner` nodes keep
    //    independent incoming/outgoing stroke directions.
    let mut in_step_vecs = vec![Vec2::new(fine_step, 0.0); n];
    let mut out_step_vecs = vec![Vec2::new(fine_step, 0.0); n];
    let mut k_ins = vec![1_i32; n];
    let mut k_outs = vec![1_i32; n];
    let mut k_in_bounds = vec![(1_i32, 1_i32); n];
    let mut k_out_bounds = vec![(1_i32, 1_i32); n];
    let mut max_k_ratios = vec![3_i32; n];

    let pick_grid_sv = |dir: Vec2, target_len: f64, max_sv_len: f64| -> Vec2 {
        let dir = snap_unit_tangent_hv(dir, 6.0);
        if dir.x.abs() < 1e-9 {
            return Vec2::new(0.0, dir.y.signum() * fine_step);
        }
        if dir.y.abs() < 1e-9 {
            return Vec2::new(dir.x.signum() * fine_step, 0.0);
        }
        let mut best_sv: Option<(Vec2, f64)> = None;
        for ux in -16_i32..=16 {
            for uy in -16_i32..=16 {
                if (ux == 0 && uy == 0) || gcd_i32(ux, uy) != 1 {
                    continue;
                }
                let cand = Vec2::new(f64::from(ux) * fine_step, f64::from(uy) * fine_step);
                if cand.dot(dir) <= 0.0 {
                    continue;
                }
                let cand_len = cand.hypot();
                if cand_len > max_sv_len {
                    continue;
                }
                let ang = angle_between_deg(cand, dir);
                if ang > 18.0 {
                    continue;
                }
                let k = (target_len / cand_len).round().max(1.0);
                let len_err = (k * cand_len - target_len).abs();
                let score = ang * 2.5 + len_err * 0.20 + cand_len * 0.12;
                if best_sv.is_none_or(|(_, bs)| score < bs) {
                    best_sv = Some((cand, score));
                }
            }
        }
        best_sv.map(|(v, _)| v).unwrap_or_else(|| {
            if dir.x.abs() >= dir.y.abs() {
                Vec2::new(dir.x.signum() * fine_step, 0.0)
            } else {
                Vec2::new(0.0, dir.y.signum() * fine_step)
            }
        })
    };

    for i in 0..n {
        let prev = (i + n - 1) % n;
        let p = segs[i].p0;
        let p_prev = segs[prev].p0;
        let p_next = segs[i].p3;
        let d_in = incoming_tangent(&segs[prev]);
        let d_out = outgoing_tangent(&segs[i]);
        let lin_raw = (p - segs[prev].h2).hypot().max(fine_step);
        let lout_raw = (segs[i].h1 - p).hypot().max(fine_step);
        let chord_prev = segs[prev].p0.distance(segs[prev].p3);
        let chord_curr = segs[i].p0.distance(segs[i].p3);
        let arc_prev = ref_arcs[prev].max(chord_prev);
        let arc_curr = ref_arcs[i].max(chord_curr);
        let min_in = if chord_prev < 24.0 {
            (0.22 * chord_prev).max(fine_step)
        } else {
            (0.16 * chord_prev).max(fine_step)
        };
        let min_out = if chord_curr < 24.0 {
            (0.22 * chord_curr).max(fine_step)
        } else {
            (0.16 * chord_curr).max(fine_step)
        };
        let max_in = (0.80 * arc_prev).max(min_in + fine_step);
        let max_out = (0.80 * arc_curr).max(min_out + fine_step);

        if !segs[i].start_smooth {
            // Corner point: optimize incoming and outgoing handle directions independently.
            let c_in = p - p_prev;
            let c_out = p_next - p;
            let dir_in = if d_in.hypot() > 1e-6 && d_in.dot(c_in) > 0.0 {
                d_in / d_in.hypot()
            } else if c_in.hypot() > 1e-6 {
                c_in / c_in.hypot()
            } else {
                Vec2::new(1.0, 0.0)
            };
            let dir_out = if d_out.hypot() > 1e-6 && d_out.dot(c_out) > 0.0 {
                d_out / d_out.hypot()
            } else if c_out.hypot() > 1e-6 {
                c_out / c_out.hypot()
            } else {
                Vec2::new(1.0, 0.0)
            };
            let max_sv_in = (0.45 * chord_prev)
                .min(1.25 * lin_raw.max(fine_step * 4.0))
                .max(fine_step * 2.0);
            let max_sv_out = (0.45 * chord_curr)
                .min(1.25 * lout_raw.max(fine_step * 4.0))
                .max(fine_step * 2.0);
            let sv_in = pick_grid_sv(dir_in, lin_raw, max_sv_in);
            let sv_out = pick_grid_sv(dir_out, lout_raw, max_sv_out);
            let sv_in_len = sv_in.hypot().max(fine_step);
            let sv_out_len = sv_out.hypot().max(fine_step);

            let mut kin_lo = (min_in / sv_in_len).ceil().max(1.0) as i32;
            let mut kin_hi = (max_in / sv_in_len).floor().max(f64::from(kin_lo)) as i32;
            let mut kout_lo = (min_out / sv_out_len).ceil().max(1.0) as i32;
            let mut kout_hi = (max_out / sv_out_len).floor().max(f64::from(kout_lo)) as i32;
            while kin_hi > 1 && !in_metric_y(p - sv_in * f64::from(kin_hi)) {
                kin_hi -= 1;
            }
            kin_lo = kin_lo.min(kin_hi);
            while kout_hi > 1 && !in_metric_y(p + sv_out * f64::from(kout_hi)) {
                kout_hi -= 1;
            }
            kout_lo = kout_lo.min(kout_hi);

            let ki = ((lin_raw / sv_in_len).round() as i32).clamp(kin_lo, kin_hi);
            let ko = ((lout_raw / sv_out_len).round() as i32).clamp(kout_lo, kout_hi);

            in_step_vecs[i] = sv_in;
            out_step_vecs[i] = sv_out;
            k_ins[i] = ki;
            k_outs[i] = ko;
            k_in_bounds[i] = (kin_lo, kin_hi);
            k_out_bounds[i] = (kout_lo, kout_hi);
            segs[prev].h2 = p - sv_in * f64::from(ki);
            segs[i].h1 = p + sv_out * f64::from(ko);
            continue;
        }

        let u_in = if d_in.hypot() > 1e-6 {
            d_in / d_in.hypot()
        } else {
            Vec2::new(1.0, 0.0)
        };
        let u_out = if d_out.hypot() > 1e-6 {
            d_out / d_out.hypot()
        } else {
            u_in
        };
        let sum = u_in + u_out;
        let mut dir = if sum.hypot() > 1e-6 {
            sum / sum.hypot()
        } else {
            u_out
        };
        // Forward-direction guard: never lock a smooth tangent 180 degrees opposite the across-chord.
        let across = p_next - p_prev;
        if across.hypot() > 1e-6 && dir.dot(across) <= 0.0 {
            dir = across / across.hypot();
        }

        let mono_y = (p.y - p_prev.y) * (p_next.y - p.y) > 0.0;
        let mono_x = (p.x - p_prev.x) * (p_next.x - p.x) > 0.0;
        let spans_x = (p_next.x - p_prev.x).abs() >= fine_step
            && (p.x - p_prev.x) * (p_next.x - p.x) >= -1e-6;
        let on_snapped_top = metric_y_clamp.1.is_some_and(|hi| {
            (p.y - hi).abs() < 1e-6 && spans_x && p.y >= p_prev.y && p.y >= p_next.y
        });
        let on_snapped_bot = metric_y_clamp.0.is_some_and(|lo| {
            (p.y - lo).abs() < 1e-6 && spans_x && p.y <= p_prev.y && p.y <= p_next.y
        });

        let mut lock = if on_snapped_top || on_snapped_bot {
            ExtremumLock::HorizontalY
        } else {
            let auto_lock = classify_smooth_hv_extremum(p_prev, p, p_next, dir, dir);
            match auto_lock {
                ExtremumLock::VerticalX if mono_y => ExtremumLock::VerticalX,
                ExtremumLock::HorizontalY if mono_x => ExtremumLock::HorizontalY,
                _ => match kinds[i] {
                    AnchorKind::ExtremumX
                        if mono_y && dir.x.abs() <= dir.y.abs() * 35.0_f64.to_radians().tan() =>
                    {
                        ExtremumLock::VerticalX
                    }
                    AnchorKind::ExtremumY
                        if mono_x && dir.y.abs() <= dir.x.abs() * 35.0_f64.to_radians().tan() =>
                    {
                        ExtremumLock::HorizontalY
                    }
                    _ => ExtremumLock::None,
                },
            }
        };

        let make_hv_sv = |lk: ExtremumLock| -> Vec2 {
            match lk {
                ExtremumLock::VerticalX => {
                    let sign = if (p_next.y - p.y).abs() >= 1.0 && mono_y {
                        (p_next.y - p.y).signum()
                    } else if (p_next.y - p_prev.y).abs() >= 1.0 {
                        (p_next.y - p_prev.y).signum()
                    } else if dir.y >= 0.0 {
                        1.0
                    } else {
                        -1.0
                    };
                    Vec2::new(0.0, sign * fine_step)
                }
                ExtremumLock::HorizontalY => {
                    let sign = if (p_next.x - p.x).abs() >= 1.0 && mono_x {
                        (p_next.x - p.x).signum()
                    } else if (p_next.x - p_prev.x).abs() >= 1.0 {
                        (p_next.x - p_prev.x).signum()
                    } else if dir.x >= 0.0 {
                        1.0
                    } else {
                        -1.0
                    };
                    Vec2::new(sign * fine_step, 0.0)
                }
                ExtremumLock::None => Vec2::new(fine_step, 0.0),
            }
        };

        let sv = if lock != ExtremumLock::None {
            make_hv_sv(lock)
        } else {
            let max_sv_len = (0.55 * chord_prev.max(chord_curr))
                .min(1.25 * lin_raw.max(lout_raw).max(fine_step * 4.0))
                .max(fine_step * 2.0);
            let mut best_sv: Option<(Vec2, f64)> = None;
            for ux in -16_i32..=16 {
                for uy in -16_i32..=16 {
                    if (ux == 0 && uy == 0) || gcd_i32(ux, uy) != 1 {
                        continue;
                    }
                    let cand = Vec2::new(f64::from(ux) * fine_step, f64::from(uy) * fine_step);
                    if cand.dot(dir) <= 0.0 {
                        continue;
                    }
                    let cand_len = cand.hypot();
                    if cand_len > max_sv_len {
                        continue;
                    }
                    let ang = angle_between_deg(cand, dir);
                    if ang > 18.0 {
                        continue;
                    }
                    let req_ki = (min_in / cand_len).ceil().max(1.0);
                    let req_ko = (min_out / cand_len).ceil().max(1.0);
                    let box_choked =
                        !in_metric_y(p - cand * req_ki) || !in_metric_y(p + cand * req_ko);
                    let ki = (lin_raw / cand_len).round().max(1.0);
                    let ko = (lout_raw / cand_len).round().max(1.0);
                    let len_err =
                        (ki * cand_len - lin_raw).abs() + (ko * cand_len - lout_raw).abs();
                    let choke_pen = if box_choked { 40.0 } else { 0.0 };
                    let score = ang * 2.5 + len_err * 0.20 + cand_len * 0.12 + choke_pen;
                    if best_sv.is_none_or(|(_, bs)| score < bs) {
                        best_sv = Some((cand, score));
                    }
                }
            }
            let chosen = best_sv.map(|(v, _)| v).unwrap_or_else(|| {
                if dir.x.abs() >= dir.y.abs() {
                    Vec2::new(dir.x.signum() * fine_step, 0.0)
                } else {
                    Vec2::new(0.0, dir.y.signum() * fine_step)
                }
            });
            // If lattice quantization nudged the diagonal vector into the H/V cone, promote to
            // exact H/V right now when monotonic so optimization and auditing stay 100% consistent.
            let check = classify_smooth_hv_extremum(p_prev, p, p_next, chosen, chosen);
            if (check == ExtremumLock::VerticalX && mono_y)
                || (check == ExtremumLock::HorizontalY && mono_x)
            {
                lock = check;
                make_hv_sv(lock)
            } else {
                chosen
            }
        };

        // If a diagonal corner node sits directly on the contour's outer bounding box edge
        // (such as a sharp 90-degree rectangle corner), nudge it slightly inward onto the corner
        // fillet so neither collinear handle pokes outside `[box_x0, box_x1] x [box_y0, box_y1]`.
        let mut p = p;
        if lock == ExtremumLock::None
            && sv.x != 0.0
            && sv.y != 0.0
            && (!in_metric_y(p - sv) || !in_metric_y(p + sv))
            && (box_x1 - box_x0) >= 8.0 * fine_step
            && (box_y1 - box_y0) >= 8.0 * fine_step
        {
            let margin_x = sv.x.abs().max(2.0 * fine_step);
            let margin_y = sv.y.abs().max(2.0 * fine_step);
            let mut nudged = p;
            if (p - sv).x < box_x0 - 0.01 || (p + sv).x < box_x0 - 0.01 {
                nudged.x = nudged.x.max(box_x0 + margin_x);
            }
            if (p - sv).x > box_x1 + 0.01 || (p + sv).x > box_x1 + 0.01 {
                nudged.x = nudged.x.min(box_x1 - margin_x);
            }
            if (p - sv).y < box_y0 - 0.01 || (p + sv).y < box_y0 - 0.01 {
                nudged.y = nudged.y.max(box_y0 + margin_y);
            }
            if (p - sv).y > box_y1 + 0.01 || (p + sv).y > box_y1 + 0.01 {
                nudged.y = nudged.y.min(box_y1 - margin_y);
            }
            nudged = quantize_point(nudged, fine_step);
            if nudged != p
                && nudged.distance(p_prev) >= min_chord
                && nudged.distance(p_next) >= min_chord
            {
                p = nudged;
                segs[i].p0 = p;
                segs[prev].p3 = p;
            }
        }

        let sv_len = sv.hypot().max(fine_step);
        let mut kin_lo = (min_in / sv_len).ceil().max(1.0) as i32;
        let mut kin_hi = (max_in / sv_len).floor().max(f64::from(kin_lo)) as i32;
        let mut kout_lo = (min_out / sv_len).ceil().max(1.0) as i32;
        let mut kout_hi = (max_out / sv_len).floor().max(f64::from(kout_lo)) as i32;

        let chord_asym =
            (chord_prev.max(chord_curr) / chord_prev.min(chord_curr).max(16.0)).clamp(1.0, 3.2);
        let max_r = ((3.2 * chord_asym).ceil() as i32).clamp(3, 10);
        max_k_ratios[i] = max_r;

        // Shrink bounds down to `1` if contour/metric box restricts handle travel.
        while kin_hi > 1 && !in_metric_y(p - sv * f64::from(kin_hi)) {
            kin_hi -= 1;
        }
        kin_lo = kin_lo.min(kin_hi);
        while kout_hi > 1 && !in_metric_y(p + sv * f64::from(kout_hi)) {
            kout_hi -= 1;
        }
        kout_lo = kout_lo.min(kout_hi);
        if kin_lo > max_r * kout_hi {
            kin_lo = (max_r * kout_hi).max(1);
            kin_hi = kin_hi.max(kin_lo);
        }
        if kout_lo > max_r * kin_hi {
            kout_lo = (max_r * kin_hi).max(1);
            kout_hi = kout_hi.max(kout_lo);
        }

        let mut ki = ((lin_raw / sv_len).round() as i32).clamp(kin_lo, kin_hi);
        let mut ko = ((lout_raw / sv_len).round() as i32).clamp(kout_lo, kout_hi);
        if ki > max_r * ko {
            let mid = ((ki + ko * max_r) / (max_r + 1)).clamp(kout_lo, kout_hi);
            ko = mid;
            ki = ki.clamp(kin_lo, (max_r * ko).min(kin_hi).max(kin_lo));
        } else if ko > max_r * ki {
            let mid = ((ko + ki * max_r) / (max_r + 1)).clamp(kin_lo, kin_hi);
            ki = mid;
            ko = ko.clamp(kout_lo, (max_r * ki).min(kout_hi).max(kout_lo));
        }

        in_step_vecs[i] = sv;
        out_step_vecs[i] = sv;
        k_ins[i] = ki;
        k_outs[i] = ko;
        k_in_bounds[i] = (kin_lo, kin_hi);
        k_out_bounds[i] = (kout_lo, kout_hi);
        segs[prev].h2 = p - sv * f64::from(ki);
        segs[i].h1 = p + sv * f64::from(ko);
    }

    // 4. Joint G2 Curvature + Boundary Fidelity + Zero-Self-Intersection Handle Optimization.
    let max_cap = if matches!(profile, TraceProfile::Clean) {
        5.5
    } else {
        8.0
    };
    let g2_rel = |s_prev: &CubicSeg, s_curr: &CubicSeg| -> f64 {
        let k_in = curvature_end(s_prev.p0, s_prev.h1, s_prev.h2, s_prev.p3);
        let k_out = curvature_start(s_curr.p0, s_curr.h1, s_curr.h2, s_curr.p3);
        (k_in - k_out).abs() / k_in.abs().max(k_out.abs()).max(5e-4)
    };

    for _sweep in 0..4 {
        for i in 0..n {
            let prev = (i + n - 1) % n;
            let prev2 = (i + n - 2) % n;
            let next = (i + 1) % n;
            let p = segs[i].p0;
            let sv_in = in_step_vecs[i];
            let sv_out = out_step_vecs[i];
            let (kin_lo, kin_hi) = k_in_bounds[i];
            let (kout_lo, kout_hi) = k_out_bounds[i];
            let max_r = max_k_ratios[i];
            let cap_prev = max_cap;
            let cap_curr = max_cap;
            let is_smooth = segs[i].start_smooth;
            let chord_prev = segs[prev].p0.distance(segs[prev].p3).max(16.0);
            let chord_curr = segs[i].p0.distance(segs[i].p3).max(16.0);

            let eval_pair = |ki: i32, ko: i32| -> Option<(f64, f64)> {
                if ki < kin_lo || ki > kin_hi || ko < kout_lo || ko > kout_hi {
                    return None;
                }
                if is_smooth && ki.max(ko) > max_r * ki.min(ko) {
                    return None;
                }
                let h2_cand = p - sv_in * f64::from(ki);
                let h1_cand = p + sv_out * f64::from(ko);
                if !in_metric_y(h2_cand) || !in_metric_y(h1_cand) {
                    return None;
                }
                let mut sp = segs[prev];
                let mut sc = segs[i];
                sp.h2 = h2_cand;
                sc.h1 = h1_cand;
                if cubic_seg_has_intra_loop(&sp)
                    || cubic_seg_has_intra_loop(&sc)
                    || cubic_seg_violates_magic_triangle(&sp)
                    || cubic_seg_violates_magic_triangle(&sc)
                    || (sp.h2 - sp.h1).dot(sp.p3 - sp.p0)
                        < -fine_step * sp.p0.distance(sp.p3) * 0.05
                    || (sc.h2 - sc.h1).dot(sc.p3 - sc.p0)
                        < -fine_step * sc.p0.distance(sc.p3) * 0.05
                    || seg_crosses_ring(&segs, prev, &sp, i, &sc)
                    || seg_crosses_ring(&segs, i, &sc, prev, &sp)
                {
                    return None;
                }
                let (rms_p, max_p) = seg_error_against_slice(&sp, &ref_slices[prev]);
                let (rms_c, max_c) = seg_error_against_slice(&sc, &ref_slices[i]);
                let g2_prev = if segs[prev].start_smooth {
                    g2_rel(&segs[prev2], &sp)
                } else {
                    0.0
                };
                let g2_next = if segs[next].start_smooth {
                    g2_rel(&sc, &segs[next])
                } else {
                    0.0
                };
                let obj = if is_smooth {
                    let g2_i = g2_rel(&sp, &sc);
                    let rel_in = (f64::from(ki) * sv_in.hypot()) / chord_prev;
                    let rel_out = (f64::from(ko) * sv_out.hypot()) / chord_curr;
                    let ratio_ln = (rel_out / rel_in.max(1e-3)).ln();
                    rms_p * rms_p
                        + rms_c * rms_c
                        + 120.0 * (g2_i * g2_i + 0.5 * g2_prev * g2_prev + 0.5 * g2_next * g2_next)
                        + 1.5 * ratio_ln * ratio_ln
                } else {
                    rms_p * rms_p + rms_c * rms_c + 60.0 * (g2_prev * g2_prev + g2_next * g2_next)
                };
                let max_over = (max_p - cap_prev).max(0.0).max((max_c - cap_curr).max(0.0));
                Some((obj, max_over))
            };

            let mut best_ki = k_ins[i];
            let mut best_ko = k_outs[i];
            let (mut best_obj, mut best_over) = if let Some(pair) = eval_pair(best_ki, best_ko) {
                pair
            } else {
                let mut fallback: Option<(i32, i32, f64, f64)> = None;
                let max_probe = 12_i32;
                for ti in 0..=max_probe {
                    let c_ki = kin_lo + ((kin_hi - kin_lo) * ti) / max_probe;
                    for to in 0..=max_probe {
                        let c_ko = kout_lo + ((kout_hi - kout_lo) * to) / max_probe;
                        if let Some((obj, over)) = eval_pair(c_ki, c_ko)
                            && fallback.is_none_or(|(_, _, bo, bv)| {
                                over + 1e-6 < bv || ((over - bv).abs() <= 1e-6 && obj + 1e-6 < bo)
                            })
                        {
                            fallback = Some((c_ki, c_ko, obj, over));
                        }
                    }
                }
                let Some((f_ki, f_ko, f_obj, f_over)) = fallback else {
                    continue;
                };
                best_ki = f_ki;
                best_ko = f_ko;
                (f_obj, f_over)
            };

            for &step in &[16_i32, 6, 2, 1] {
                for _iter in 0..4 {
                    let mut improved = false;
                    let base_ki = best_ki;
                    let base_ko = best_ko;
                    for d_in in [-2 * step, -step, 0, step, 2 * step] {
                        for d_out in [-2 * step, -step, 0, step, 2 * step] {
                            if d_in == 0 && d_out == 0 {
                                continue;
                            }
                            let c_ki = (base_ki + d_in).clamp(kin_lo, kin_hi);
                            let c_ko = (base_ko + d_out).clamp(kout_lo, kout_hi);
                            let Some((obj, over)) = eval_pair(c_ki, c_ko) else {
                                continue;
                            };
                            let better = if best_over > 1e-6 {
                                over + 1e-6 < best_over
                                    || ((over - best_over).abs() <= 1e-6 && obj + 1e-6 < best_obj)
                            } else {
                                over <= 1e-6 && obj + 1e-6 < best_obj
                            };
                            if better {
                                best_ki = c_ki;
                                best_ko = c_ko;
                                best_obj = obj;
                                best_over = over;
                                improved = true;
                            }
                        }
                    }
                    if !improved {
                        break;
                    }
                }
            }

            k_ins[i] = best_ki;
            k_outs[i] = best_ko;
            segs[prev].h2 = p - sv_in * f64::from(best_ki);
            segs[i].h1 = p + sv_out * f64::from(best_ko);
        }
    }

    // 4b. Post-relaxation safety retraction: if any tight corner/hairpin still crosses or
    //     violates the Magic Triangle, retract offending handles down cleanly.
    for _pass in 0..8 {
        let crossings = count_ring_self_intersections(&segs, 16);
        let mt_bad: Vec<usize> = (0..n)
            .filter(|&idx| cubic_seg_violates_magic_triangle(&segs[idx]))
            .collect();
        if crossings.is_empty() && mt_bad.is_empty() {
            break;
        }
        let mut retracted = false;
        for (sa, sb) in &crossings {
            for &idx in &[*sa, *sb] {
                let next = (idx + 1) % n;
                if k_outs[idx] > 1 {
                    k_outs[idx] = (k_outs[idx] / 2).max(1);
                    segs[idx].h1 = segs[idx].p0 + out_step_vecs[idx] * f64::from(k_outs[idx]);
                    retracted = true;
                }
                if k_ins[next] > 1 {
                    k_ins[next] = (k_ins[next] / 2).max(1);
                    segs[idx].h2 = segs[idx].p3 - in_step_vecs[next] * f64::from(k_ins[next]);
                    retracted = true;
                }
            }
        }
        for &idx in &mt_bad {
            let next = (idx + 1) % n;
            let prev = (idx + n - 1) % n;
            if k_outs[idx] > 1 {
                k_outs[idx] = ((k_outs[idx] * 3) / 4).max(1).min(k_outs[idx] - 1);
                segs[idx].h1 = segs[idx].p0 + out_step_vecs[idx] * f64::from(k_outs[idx]);
                if segs[idx].start_smooth && k_ins[idx] > 3 * k_outs[idx] {
                    k_ins[idx] = (3 * k_outs[idx]).max(1);
                    segs[prev].h2 = segs[idx].p0 - in_step_vecs[idx] * f64::from(k_ins[idx]);
                }
                retracted = true;
            }
            if k_ins[next] > 1 {
                k_ins[next] = ((k_ins[next] * 3) / 4).max(1).min(k_ins[next] - 1);
                segs[idx].h2 = segs[idx].p3 - in_step_vecs[next] * f64::from(k_ins[next]);
                if segs[next].start_smooth && k_outs[next] > 3 * k_ins[next] {
                    k_outs[next] = (3 * k_ins[next]).max(1);
                    segs[next].h1 = segs[next].p0 + out_step_vecs[next] * f64::from(k_outs[next]);
                }
                retracted = true;
            }
        }
        if !retracted {
            if !crossings.is_empty() {
                // Last-resort straighten crossing segments to clean 1/3-2/3 chord cubics.
                for (sa, sb) in crossings {
                    for idx in [sa, sb] {
                        let next = (idx + 1) % n;
                        segs[idx].h1 =
                            quantize_point(segs[idx].p0.lerp(segs[idx].p3, 1.0 / 3.0), fine_step);
                        segs[idx].h2 =
                            quantize_point(segs[idx].p0.lerp(segs[idx].p3, 2.0 / 3.0), fine_step);
                        segs[idx].start_smooth = false;
                        segs[next].start_smooth = false;
                    }
                }
            }
            break;
        }
    }

    // 5. Post-relaxation H/V extremum lock consistency pass so nudged nodes never leave a
    //    non-H/V extremum handle (only when monotonic and non-crossing).
    for i in 0..n {
        if !segs[i].start_smooth {
            continue;
        }
        let prev = (i + n - 1) % n;
        let p = segs[i].p0;
        let p_prev = segs[prev].p0;
        let p_next = segs[i].p3;
        let d_in = incoming_tangent(&segs[prev]);
        let d_out = outgoing_tangent(&segs[i]);
        match classify_smooth_hv_extremum(p_prev, p, p_next, d_in, d_out) {
            ExtremumLock::VerticalX
                if (p.y - p_prev.y) * (p_next.y - p.y) > 0.0
                    && ((segs[prev].h2.x - p.x).abs() > 0.5
                        || (segs[i].h1.x - p.x).abs() > 0.5) =>
            {
                let sign_y = (p_next.y - p.y).signum();
                let sign = if sign_y == 0.0 { 1.0 } else { sign_y };
                let q_in = quantize_scalar((p.y - segs[prev].h2.y).abs(), fine_step).max(fine_step);
                let q_out = quantize_scalar((segs[i].h1.y - p.y).abs(), fine_step).max(fine_step);
                let mut sp = segs[prev];
                let mut sc = segs[i];
                sp.h2 = Point::new(p.x, p.y - sign * q_in);
                sc.h1 = Point::new(p.x, p.y + sign * q_out);
                if !seg_crosses_ring(&segs, prev, &sp, i, &sc)
                    && !seg_crosses_ring(&segs, i, &sc, prev, &sp)
                    && !cubic_seg_violates_magic_triangle(&sp)
                    && !cubic_seg_violates_magic_triangle(&sc)
                {
                    segs[prev] = sp;
                    segs[i] = sc;
                }
            }
            ExtremumLock::HorizontalY
                if (p.x - p_prev.x) * (p_next.x - p.x) > 0.0
                    && ((segs[prev].h2.y - p.y).abs() > 0.5
                        || (segs[i].h1.y - p.y).abs() > 0.5) =>
            {
                let sign_x = (p_next.x - p.x).signum();
                let sign = if sign_x == 0.0 { 1.0 } else { sign_x };
                let q_in = quantize_scalar((p.x - segs[prev].h2.x).abs(), fine_step).max(fine_step);
                let q_out = quantize_scalar((segs[i].h1.x - p.x).abs(), fine_step).max(fine_step);
                let mut sp = segs[prev];
                let mut sc = segs[i];
                sp.h2 = Point::new(p.x - sign * q_in, p.y);
                sc.h1 = Point::new(p.x + sign * q_out, p.y);
                if !seg_crosses_ring(&segs, prev, &sp, i, &sc)
                    && !seg_crosses_ring(&segs, i, &sc, prev, &sp)
                    && !cubic_seg_violates_magic_triangle(&sp)
                    && !cubic_seg_violates_magic_triangle(&sc)
                {
                    segs[prev] = sp;
                    segs[i] = sc;
                }
            }
            _ => {}
        }
    }

    mixed_ring_to_contour(&segs)
}

/// Filter tiny accidental ink-bleed pinholes (`area < 180 sq fu`) adjacent to deep outer
/// concave corners/bays (`<= 24 u` from centroid) on `Photo`/`Wild` scans while preserving
/// deliberate decorative eyelets (`area >= 180 sq fu`).
fn filter_accidental_notch_pinholes(ref_contours: &mut Vec<Vec<kurbo::Point>>) {
    if ref_contours.len() <= 1 {
        return;
    }
    let mut concave_bays: Vec<kurbo::Point> = Vec::new();
    for poly in ref_contours.iter() {
        if signed_polygon_area(poly) <= 0.0 || poly.len() < 12 {
            continue;
        }
        let resampled = resample_closed_ring(poly, 24);
        let n = resampled.len();
        let perim: f64 = (0..n)
            .map(|i| resampled[i].distance(resampled[(i + 1) % n]))
            .sum();
        let avg_ds = (perim / n as f64).max(0.5);
        let w = ((14.0 / avg_ds).round() as usize).clamp(2, (n / 8).max(2));
        for k in 0..n {
            let v_in = resampled[k] - resampled[(k + n - w) % n];
            let v_out = resampled[(k + w) % n] - resampled[k];
            if signed_turn_deg(v_in, v_out) <= -48.0 {
                concave_bays.push(resampled[k]);
            }
        }
    }
    if concave_bays.is_empty() {
        return;
    }
    ref_contours.retain(|poly| {
        let area = signed_polygon_area(poly);
        if area >= 0.0 || area.abs() >= 180.0 || poly.is_empty() {
            return true;
        }
        let cx = poly.iter().map(|p| p.x).sum::<f64>() / poly.len() as f64;
        let cy = poly.iter().map(|p| p.y).sum::<f64>() / poly.len() as f64;
        let centroid = kurbo::Point::new(cx, cy);
        !concave_bays
            .iter()
            .any(|&bay| centroid.distance(bay) <= 24.0)
    });
}

/// Strip secondary ink components touching the left (`x == 0`) or right (`x == w - 1`) crop
/// border when a larger interior primary component exists, preventing clipped neighbor slivers
/// (like `i` beside `j`) from skewing horizontal 50%-ink bounds on raw specimen crops.
fn strip_border_sliver_components(sub: &image::GrayImage, invert: bool) -> image::GrayImage {
    let (cw, ch) = sub.dimensions();
    if cw < 4 || ch < 4 {
        return sub.clone();
    }
    let w = cw as usize;
    let h = ch as usize;
    let mut visited = vec![false; w * h];
    struct InkComponent {
        pixels: Vec<(u32, u32)>,
        min_x: u32,
        max_x: u32,
    }
    let mut components: Vec<InkComponent> = Vec::new();
    let mut stack: Vec<(u32, u32)> = Vec::new();
    for y in 0..ch {
        for x in 0..cw {
            let idx = y as usize * w + x as usize;
            if visited[idx] || !is_ink_pixel(sub.get_pixel(x, y).0[0], invert) {
                continue;
            }
            visited[idx] = true;
            stack.push((x, y));
            let mut pixels = Vec::new();
            let mut min_x = x;
            let mut max_x = x + 1;
            while let Some((px, py)) = stack.pop() {
                pixels.push((px, py));
                min_x = min_x.min(px);
                max_x = max_x.max(px + 1);
                let x_lo = px.saturating_sub(1);
                let x_hi = (px + 1).min(cw - 1);
                let y_lo = py.saturating_sub(1);
                let y_hi = (py + 1).min(ch - 1);
                for ny in y_lo..=y_hi {
                    for nx in x_lo..=x_hi {
                        let nidx = ny as usize * w + nx as usize;
                        if !visited[nidx] && is_ink_pixel(sub.get_pixel(nx, ny).0[0], invert) {
                            visited[nidx] = true;
                            stack.push((nx, ny));
                        }
                    }
                }
            }
            components.push(InkComponent {
                pixels,
                min_x,
                max_x,
            });
        }
    }
    if components.len() <= 1 {
        return sub.clone();
    }
    // Primary component: largest component by interior (non-border-edge) pixel count.
    let mut primary_idx = 0_usize;
    let mut best_score = 0_usize;
    for (idx, comp) in components.iter().enumerate() {
        let touches_side = comp.min_x == 0 || comp.max_x >= cw;
        let score = if touches_side {
            comp.pixels.len() / 2
        } else {
            comp.pixels.len()
        };
        if score > best_score {
            best_score = score;
            primary_idx = idx;
        }
    }
    let primary_len = components[primary_idx].pixels.len();
    let mut out = sub.clone();
    let bg = if invert { 0_u8 } else { 255_u8 };
    let mut wiped = vec![false; w * h];
    let mut kept = vec![false; w * h];
    let mut any_wiped = false;
    for (idx, comp) in components.iter().enumerate() {
        let touches_side = comp.min_x == 0 || comp.max_x >= cw;
        let comp_w = comp.max_x.saturating_sub(comp.min_x);
        let is_sliver = idx != primary_idx
            && touches_side
            && (comp_w <= (cw / 3).max(2) || comp.pixels.len() * 5 < primary_len * 2);
        for &(px, py) in &comp.pixels {
            let p_idx = py as usize * w + px as usize;
            if is_sliver {
                wiped[p_idx] = true;
                out.put_pixel(px, py, image::Luma([bg]));
                any_wiped = true;
            } else {
                kept[p_idx] = true;
            }
        }
    }
    if any_wiped {
        for y in 0..ch {
            for x in 0..cw {
                let p_idx = y as usize * w + x as usize;
                if wiped[p_idx] || kept[p_idx] {
                    continue;
                }
                let mut near_wiped = false;
                let mut near_kept = false;
                for ny in y.saturating_sub(1)..=(y + 1).min(ch - 1) {
                    for nx in x.saturating_sub(1)..=(x + 1).min(cw - 1) {
                        let nidx = ny as usize * w + nx as usize;
                        near_wiped |= wiped[nidx];
                        near_kept |= kept[nidx];
                    }
                }
                if near_wiped && !near_kept {
                    out.put_pixel(x, y, image::Luma([bg]));
                }
            }
        }
    }
    out
}

/// First-principles economical smooth sub-pixel boundary fitter for `Organic` and `SmoothG2`
/// traces (`smooth_keep_corner_deg >= 179.5`, non-`Chamfered`).
fn trace_smooth_subpixel_contours(
    sub: &image::GrayImage,
    calibration: TraceCalibration,
    downsample_x_correction: f64,
    orig_fupp: f64,
    x_reg: Option<HorizontalRegistration>,
    profile: TraceProfile,
    invert: bool,
    quality: TraceQualityOptions,
) -> Result<(Vec<DrawingContour>, Option<VerticalAffine>), String> {
    use img2bez::image::imageops;
    use kurbo::Point;

    let ink_gray = orient_ink_gray(sub, invert);
    let threshold = compute_ink_threshold(&ink_gray);
    let (w_in, h_in) = ink_gray.dimensions();
    let up: u32 = if w_in.max(h_in) < 384 && !quality.recover_valleys {
        (384 / w_in.max(h_in)).clamp(2, 4)
    } else {
        1
    };
    let upscaled = if up > 1 {
        imageops::resize(
            &ink_gray,
            w_in * up,
            h_in * up,
            imageops::FilterType::CatmullRom,
        )
    } else {
        ink_gray
    };
    let sigma = if quality.recover_valleys {
        0.55 * up as f32
    } else if matches!(profile, TraceProfile::Clean) {
        0.45 * up as f32
    } else {
        0.85 * up as f32
    };
    let blurred = imageops::blur(&upscaled, sigma);
    let iso = f64::from(threshold) + 0.5;
    let raw_loops = extract_marching_squares_loops(&blurred, iso);

    let fupp_up = calibration.font_units_per_pixel / f64::from(up);
    let baseline_y_up = calibration.pixel_baseline_y * f64::from(up);
    let map_pt = |p: Point| -> Point {
        let corrected_x = p.x * fupp_up * downsample_x_correction;
        let fx = if let Some(reg) = x_reg {
            let px_in_orig_crop = corrected_x / orig_fupp.max(1e-9);
            reg.raw_left_fu
                + (px_in_orig_crop - reg.restored_left_in_crop_px)
                    * (reg.raw_width_fu / reg.restored_width_px.max(1e-6))
        } else {
            calibration.font_x_at_left + corrected_x
        };
        let fy = calibration.font_baseline_y + fupp_up * (baseline_y_up - p.y);
        Point::new(fx, fy)
    };

    let all_font_loops: Vec<Vec<Point>> = raw_loops
        .into_iter()
        .map(|pts| pts.into_iter().map(map_pt).collect())
        .collect();
    if all_font_loops.is_empty() {
        return Ok((Vec::new(), None));
    }
    let mut ref_contours: Vec<Vec<Point>> = all_font_loops
        .iter()
        .filter(|pts| {
            let (x0, y0, x1, y1) = polygon_bbox(pts);
            (x1 - x0) >= 4.0 && (y1 - y0) >= 4.0 && signed_polygon_area(pts).abs() >= 12.0
        })
        .cloned()
        .collect();
    if ref_contours.is_empty()
        && let Some(largest) = all_font_loops.into_iter().max_by(|a, b| {
            signed_polygon_area(a)
                .abs()
                .total_cmp(&signed_polygon_area(b).abs())
        })
    {
        ref_contours.push(largest);
    }
    normalize_winding_by_depth(&mut ref_contours);
    if !matches!(profile, TraceProfile::Clean) {
        filter_accidental_notch_pinholes(&mut ref_contours);
    }

    let is_font_garden = quality.standard == crate::font::standard::DesignStandard::FontGarden;
    let fine_step = if is_font_garden { 2.0 } else { 1.0 };
    let is_clean = matches!(profile, TraceProfile::Clean);
    let preserve_concave_corners = !matches!(quality.mode, TraceModeChoice::SmoothG2);
    let max_disp = if is_clean { 1.2 } else { 2.2 };
    let single_tol = if is_clean { 4.2 } else { 8.0 };
    let sub_tol = if is_clean { 2.4 } else { 4.6 };
    let straight_tol = if is_clean { 6.0 } else { 7.5 };
    let internal_extrema_tol = if is_clean { 8.5 } else { 14.0 };

    let mut contours: Vec<DrawingContour> = Vec::with_capacity(ref_contours.len());
    let mut all_anchor_kinds: Vec<Vec<AnchorKind>> = Vec::with_capacity(ref_contours.len());
    let mut kept_refs: Vec<Vec<Point>> = Vec::with_capacity(ref_contours.len());

    for ref_poly in ref_contours {
        let resampled = resample_closed_ring(&ref_poly, 24);
        let smoothed = taubin_smooth_ring(&resampled, max_disp);
        let tangents = compute_ring_tangents(&smoothed);
        let anchors =
            select_smooth_anchors(&smoothed, &tangents, is_clean, preserve_concave_corners);
        if anchors.len() < 2 {
            continue;
        }
        let n = smoothed.len();
        let perim: f64 = (0..n)
            .map(|i| smoothed[i].distance(smoothed[(i + 1) % n]))
            .sum();

        let mut fitted_segs: Vec<CubicSeg> = Vec::new();
        let mut fitted_kinds: Vec<AnchorKind> = Vec::new();
        let na = anchors.len();
        for i in 0..na {
            let a = anchors[i];
            let b = anchors[(i + 1) % na];
            let steps = if b.idx > a.idx {
                b.idx - a.idx
            } else {
                n - a.idx + b.idx
            };
            let mut span_pts = Vec::with_capacity(steps + 1);
            let mut span_tangents = Vec::with_capacity(steps + 1);
            for s in 0..=steps {
                let idx = (a.idx + s) % n;
                span_pts.push(smoothed[idx]);
                span_tangents.push(tangents[idx]);
            }
            if let Some(seg) = fit_single_cubic_span(
                a,
                b,
                &span_pts,
                &span_tangents,
                fine_step,
                single_tol,
                straight_tol,
            ) {
                fitted_segs.push(seg);
                fitted_kinds.push(a.kind);
            } else {
                for (seg, kind) in fit_span_with_kurbo_simplify(
                    a,
                    b,
                    &span_pts,
                    &span_tangents,
                    perim,
                    fine_step,
                    sub_tol,
                ) {
                    fitted_segs.push(seg);
                    fitted_kinds.push(kind);
                }
            }
        }
        if fitted_segs.len() >= 2 {
            // Subdivide missing H/V extrema in lockstep with `fitted_kinds`, guarding against
            // baking overshooting Bezier loops into bogus reversed Extremum nodes.
            {
                use kurbo::{CubicBez, ParamCurve as _, ParamCurveExtrema as _};
                let (gx0, gy0, gx1, gy1) =
                    polygon_bbox(&fitted_segs.iter().map(|s| s.p0).collect::<Vec<_>>());
                let max_segs = fitted_segs.len().saturating_mul(3).saturating_add(8);
                let boundary_guard = single_tol.max(6.0);
                let mut idx = 0;
                while idx < fitted_segs.len() && fitted_segs.len() < max_segs {
                    let seg = fitted_segs[idx];
                    let bez = CubicBez::new(seg.p0, seg.h1, seg.h2, seg.p3);
                    let min_x = seg.p0.x.min(seg.p3.x);
                    let max_x = seg.p0.x.max(seg.p3.x);
                    let min_y = seg.p0.y.min(seg.p3.y);
                    let max_y = seg.p0.y.max(seg.p3.y);
                    let mut saw_overshoot = false;
                    let split = bez.extrema().into_iter().find_map(|t| {
                        if !(0.06..=0.94).contains(&t) {
                            return None;
                        }
                        let pt = bez.eval(t);
                        let global_x = pt.x < gx0 - 2.0 || pt.x > gx1 + 2.0;
                        let global_y = pt.y < gy0 - 2.0 || pt.y > gy1 + 2.0;
                        let local_x = pt.x < min_x - internal_extrema_tol
                            || pt.x > max_x + internal_extrema_tol;
                        let local_y = pt.y < min_y - internal_extrema_tol
                            || pt.y > max_y + internal_extrema_tol;
                        if !(global_x || local_x || global_y || local_y) {
                            return None;
                        }
                        // Reject overshoot extrema that leave the real ink boundary.
                        if point_to_polyline_dist(pt, &smoothed, true) > boundary_guard {
                            saw_overshoot = true;
                            return None;
                        }
                        if seg.p0.distance(pt) < 18.0 || pt.distance(seg.p3) < 18.0 {
                            return None;
                        }
                        if global_x || local_x {
                            Some((t, AnchorKind::ExtremumX))
                        } else {
                            Some((t, AnchorKind::ExtremumY))
                        }
                    });
                    if saw_overshoot {
                        let chord = seg.p0.distance(seg.p3).max(fine_step * 3.0);
                        let cap = chord * 0.35;
                        let v1 = seg.h1 - seg.p0;
                        let v2 = seg.p3 - seg.h2;
                        if v1.hypot() > cap {
                            fitted_segs[idx].h1 = seg.p0 + (v1 / v1.hypot()) * cap;
                        }
                        if v2.hypot() > cap {
                            fitted_segs[idx].h2 = seg.p3 - (v2 / v2.hypot()) * cap;
                        }
                        idx += 1;
                        continue;
                    }
                    if let Some((t, new_kind)) = split {
                        let left = bez.subsegment(0.0..t);
                        let right = bez.subsegment(t..1.0);
                        fitted_segs[idx] = CubicSeg {
                            p0: left.p0,
                            h1: left.p1,
                            h2: left.p2,
                            p3: left.p3,
                            start_smooth: seg.start_smooth,
                            is_line: false,
                        };
                        fitted_segs.insert(
                            idx + 1,
                            CubicSeg {
                                p0: right.p0,
                                h1: right.p1,
                                h2: right.p2,
                                p3: right.p3,
                                start_smooth: true,
                                is_line: false,
                            },
                        );
                        fitted_kinds.insert(idx + 1, new_kind);
                        continue;
                    }
                    idx += 1;
                }
            }
            contours.push(mixed_ring_to_contour(&fitted_segs));
            all_anchor_kinds.push(fitted_kinds);
            kept_refs.push(ref_poly);
        }
    }

    let (metric_y_clamp, applied_v_aff) = if quality.snap_to_metrics {
        let (clamp, v_aff) = register_contours_to_metric_bands(
            &mut contours,
            quality.target_x_height,
            quality.target_cap_height,
            is_font_garden,
        );
        if let Some(aff) = v_aff {
            for ref_poly in &mut kept_refs {
                for pt in ref_poly {
                    pt.y = aff.new_min_y + (pt.y - aff.min_y) * aff.scale_y;
                }
            }
        }
        (clamp, v_aff)
    } else {
        ((None, None), None)
    };

    let relaxed: Vec<DrawingContour> = contours
        .iter()
        .zip(all_anchor_kinds.iter())
        .zip(kept_refs.iter())
        .map(|((contour, kinds), ref_poly)| {
            relax_smooth_contour_on_grid(
                contour,
                kinds,
                ref_poly,
                fine_step,
                metric_y_clamp,
                profile,
            )
        })
        .collect();

    Ok((relaxed, applied_v_aff))
}

#[derive(Clone, Copy, Debug)]
struct HorizontalRegistration {
    raw_left_fu: f64,
    raw_width_fu: f64,
    restored_left_in_crop_px: f64,
    restored_width_px: f64,
}

/// Trace a pre-cropped grayscale subimage with optional valley recovery and organic G2 fairing.
///
/// Returned `calibration` always stays in the original `sub` pixel coordinate system (matching
/// `cell_bounds_px`), even when `sub` is downsampled or upscaled internally for `img2bez`.
fn trace_cropped_subimage(
    sub: image::GrayImage,
    calibration: TraceCalibration,
    profile: TraceProfile,
    invert: bool,
    quality: TraceQualityOptions,
) -> Result<(Vec<DrawingContour>, TraceCalibration), String> {
    let (contours, cal, _) =
        trace_cropped_subimage_registered(sub, calibration, profile, invert, quality, None)?;
    Ok((contours, cal))
}

fn trace_cropped_subimage_registered(
    mut sub: image::GrayImage,
    mut calibration: TraceCalibration,
    profile: TraceProfile,
    invert: bool,
    quality: TraceQualityOptions,
    mut x_reg: Option<HorizontalRegistration>,
) -> Result<
    (
        Vec<DrawingContour>,
        TraceCalibration,
        Option<VerticalAffine>,
    ),
    String,
> {
    use img2bez::PointKind;
    use img2bez::image::{GenericImage as _, Luma, imageops};

    let (orig_cw, orig_ch) = sub.dimensions();
    if orig_cw == 0 || orig_ch == 0 {
        return Err("empty trace crop region".into());
    }
    let returned_calibration = calibration;
    let orig_fupp = calibration.font_units_per_pixel;

    // Add a 4-pixel background margin around `sub` with exact calibration compensation so ink
    // touching the crop border is never clipped during pre-blur or iso-contour extraction.
    const GUARD_PAD_PX: u32 = 4;
    let bg_luma = if invert { 0_u8 } else { 255_u8 };
    let mut padded = image::GrayImage::from_pixel(
        orig_cw + GUARD_PAD_PX * 2,
        orig_ch + GUARD_PAD_PX * 2,
        Luma([bg_luma]),
    );
    padded
        .copy_from(&sub, GUARD_PAD_PX, GUARD_PAD_PX)
        .map_err(|error| format!("pad trace crop: {error}"))?;
    sub = padded;
    calibration.font_x_at_left -= f64::from(GUARD_PAD_PX) * orig_fupp;
    calibration.pixel_baseline_y += f64::from(GUARD_PAD_PX);
    if let Some(reg) = x_reg.as_mut() {
        reg.restored_left_in_crop_px += f64::from(GUARD_PAD_PX);
    }

    let (cw, ch) = sub.dimensions();
    let max_edge = cw.max(ch);
    let pixels = u64::from(cw) * u64::from(ch);
    let mut downsample_x_correction = 1.0_f64;
    if max_edge > MAX_TRACE_IMAGE_EDGE || pixels > MAX_TRACE_IMAGE_PIXELS {
        let edge_scale = f64::from(MAX_TRACE_IMAGE_EDGE) / f64::from(max_edge);
        let pixel_scale = (MAX_TRACE_IMAGE_PIXELS as f64 / pixels as f64).sqrt();
        let scale = edge_scale.min(pixel_scale).min(1.0);
        let new_w = ((f64::from(cw) * scale).floor() as u32).clamp(1, MAX_TRACE_IMAGE_EDGE);
        let new_h = ((f64::from(ch) * scale).floor() as u32).clamp(1, MAX_TRACE_IMAGE_EDGE);
        let actual_scale_y = f64::from(new_h) / f64::from(ch);
        downsample_x_correction = (f64::from(cw) * actual_scale_y) / f64::from(new_w);
        sub = imageops::resize(&sub, new_w, new_h, imageops::FilterType::Triangle);
        calibration.font_units_per_pixel /= actual_scale_y;
        calibration.pixel_baseline_y *= actual_scale_y;
    }

    let mut upscale_factor = 1_u32;
    if quality.recover_valleys {
        let (deconvolved, scale) = recover_ink_bled_valleys(sub, &mut calibration);
        sub = deconvolved;
        upscale_factor = scale;
    }

    let (width, height) = sub.dimensions();
    calibration.validate(height)?;

    let is_font_garden = quality.standard == crate::font::standard::DesignStandard::FontGarden;
    let fine_step = if is_font_garden { 2.0 } else { 1.0 };
    let use_smooth_subpixel_fitter = matches!(
        quality.mode,
        TraceModeChoice::Organic | TraceModeChoice::SmoothG2
    ) && quality.smooth_keep_corner_deg >= 179.5
        && quality.design_style != crate::font::standard::DesignStyle::Chamfered;

    let (contours, applied_v_aff) = if use_smooth_subpixel_fitter {
        trace_smooth_subpixel_contours(
            &sub,
            calibration,
            downsample_x_correction,
            orig_fupp,
            x_reg,
            profile,
            invert,
            quality,
        )?
    } else {
        let true_em_height = (f64::from(height) * calibration.font_units_per_pixel).max(16.0);

        let mut options = img2bez::TraceOptions::for_profile(profile.to_img2bez());
        options.verbose = false;
        options.invert = invert;
        options.em_height = true_em_height;
        options.cleanup_max_deviation = Some(4.5);
        options.mode = match quality.mode {
            TraceModeChoice::Organic | TraceModeChoice::Balanced => img2bez::TraceMode::Default,
            other => other.to_img2bez(),
        };
        if is_font_garden {
            options.grid = 2;
            options.structure_grid = 8;
        } else {
            options.grid = i32::from(!quality.allow_off_grid_handles);
            options.structure_grid = 0;
        }
        if quality.recover_valleys {
            options.auto_pre_blur = false;
            options.pre_blur = 0.65;
            if upscale_factor > 1 {
                options.min_contour_area = 25.0 * f64::from(upscale_factor * upscale_factor);
            }
        } else if matches!(profile, TraceProfile::Photo) {
            // Gentle resolution-aware Gaussian de-texturing (`~1.4 px` after `img2bez`'s low-res
            // 4x upscale) clears scan/paper grain without blurring shut 2-pixel decorative eyelets.
            options.auto_pre_blur = false;
            options.pre_blur =
                (0.0038 * f64::from(orig_cw.max(orig_ch)).max(368.0)).clamp(1.35, 2.2);
        }

        let outline = img2bez::trace_gray(width, height, sub.into_raw(), &options)
            .map_err(|error| format!("img2bez trace failed: {error}"))?;
        let factor = (f64::from(height) * calibration.font_units_per_pixel) / true_em_height;
        let vertical_offset = calibration.font_baseline_y
            + calibration.font_units_per_pixel * (calibration.pixel_baseline_y - f64::from(height));
        let run_grid_snap = matches!(
            quality.mode,
            TraceModeChoice::Organic | TraceModeChoice::Balanced
        ) || (matches!(quality.mode, TraceModeChoice::SmoothG2)
            && (!quality.allow_off_grid_handles || is_font_garden));
        let round_immediately =
            !run_grid_snap && (!quality.allow_off_grid_handles || is_font_garden);
        let map_x = |raw_x: f64| -> f64 {
            let corrected = raw_x * factor * downsample_x_correction;
            if let Some(reg) = x_reg {
                let px_in_orig_crop = corrected / orig_fupp.max(1e-9);
                reg.raw_left_fu
                    + (px_in_orig_crop - reg.restored_left_in_crop_px)
                        * (reg.raw_width_fu / reg.restored_width_px.max(1e-6))
            } else {
                calibration.font_x_at_left + corrected
            }
        };
        let mut contours = outline
            .contours
            .into_iter()
            .map(|contour| DrawingContour {
                points: contour
                    .points
                    .into_iter()
                    .map(|point| {
                        let px = map_x(point.x);
                        let py = point.y * factor + vertical_offset;
                        DrawingPoint {
                            x: if round_immediately {
                                quantize_scalar(px, fine_step)
                            } else {
                                px
                            },
                            y: if round_immediately {
                                quantize_scalar(py, fine_step)
                            } else {
                                py
                            },
                            kind: match point.kind {
                                PointKind::Move => DrawingPointType::Move,
                                PointKind::Line => DrawingPointType::Line,
                                PointKind::Curve => DrawingPointType::Curve,
                                PointKind::QCurve => DrawingPointType::Qcurve,
                                PointKind::OffCurve => DrawingPointType::Offcurve,
                            },
                            smooth: point.smooth,
                        }
                    })
                    .collect(),
            })
            .collect::<Vec<_>>();

        // Drop invalid `< 2`-on-curve degenerate dots emitted by raw bitmap tracing across all modes.
        contours.retain(|contour| {
            contour
                .points
                .iter()
                .filter(|p| p.kind != DrawingPointType::Offcurve)
                .count()
                >= 2
        });

        prepare_mode_topology(&mut contours, quality);
        if matches!(
            quality.mode,
            TraceModeChoice::Organic | TraceModeChoice::Balanced | TraceModeChoice::SmoothG2
        ) {
            insert_missing_hv_extrema(&mut contours);
        }

        insert_missing_hv_extrema(&mut contours);

        let (metric_y_clamp, v_aff) = if quality.snap_to_metrics {
            register_contours_to_metric_bands(
                &mut contours,
                quality.target_x_height,
                quality.target_cap_height,
                is_font_garden,
            )
        } else {
            ((None, None), None)
        };

        if run_grid_snap {
            contours = snap_contours_preserving_img2bez(contours, quality, metric_y_clamp);
            if quality.design_style == crate::font::standard::DesignStyle::Chamfered {
                let chamfer_size = if is_font_garden { 16.0 } else { 14.0 };
                contours = apply_dyadic_chamfers(contours, fine_step, chamfer_size);
            }
            // Drop only sub-pixel zero-area slivers (`< 4 u`) while keeping genuine decorative eyelets.
            if contours.len() > 1 {
                let kept: Vec<DrawingContour> = contours
                    .iter()
                    .filter(|contour| {
                        let (mut x0, mut y0, mut x1, mut y1) = (
                            f64::INFINITY,
                            f64::INFINITY,
                            f64::NEG_INFINITY,
                            f64::NEG_INFINITY,
                        );
                        for p in &contour.points {
                            if p.kind != DrawingPointType::Offcurve {
                                x0 = x0.min(p.x);
                                y0 = y0.min(p.y);
                                x1 = x1.max(p.x);
                                y1 = y1.max(p.y);
                            }
                        }
                        (x1 - x0) >= 4.0 && (y1 - y0) >= 4.0
                    })
                    .cloned()
                    .collect();
                if !kept.is_empty() {
                    contours = kept;
                }
            }
        }
        (contours, v_aff)
    };

    let generated = contours.iter().map(Into::into).collect::<Vec<_>>();
    crate::font::generated::validate_contours(&generated)
        .map_err(|error| format!("traced draft geometry: {error}"))?;
    Ok((contours, returned_calibration, applied_v_aff))
}

/// Crop a grayscale cell, downsample safely if it exceeds `img2bez` limits, and trace it.
fn trace_cropped_cell(
    gray: &image::GrayImage,
    crop: [u32; 4],
    calibration: TraceCalibration,
    profile: TraceProfile,
    invert: bool,
    quality: TraceQualityOptions,
) -> Result<(Vec<DrawingContour>, TraceCalibration, image::GrayImage), String> {
    use img2bez::image::imageops;

    let [cx, cy, cw, ch] = clamp_crop_rect(crop, gray.width(), gray.height())?;
    let sub = imageops::crop_imm(gray, cx, cy, cw, ch).to_image();
    let (contours, cal) =
        trace_cropped_subimage(sub.clone(), calibration, profile, invert, quality)?;
    Ok((contours, cal, sub))
}

fn contours_x_bounds(contours: &[DrawingContour]) -> Option<(f64, f64)> {
    use kurbo::{CubicBez, Shape as _};

    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    for contour in contours {
        if let Some(segs) = contour_to_cubic_ring(contour) {
            for seg in &segs {
                let bb = CubicBez::new(seg.p0, seg.h1, seg.h2, seg.p3).bounding_box();
                min_x = min_x.min(bb.x0);
                max_x = max_x.max(bb.x1);
            }
        } else {
            for point in &contour.points {
                min_x = min_x.min(point.x);
                max_x = max_x.max(point.x);
            }
        }
    }
    (min_x.is_finite() && max_x.is_finite()).then_some((min_x, max_x))
}

fn shift_contours_x(contours: &mut [DrawingContour], dx: f64, grid_step: Option<f64>) {
    let shift = match grid_step {
        Some(step) => quantize_scalar(dx, step),
        None => dx.round(),
    };
    for contour in contours {
        for point in &mut contour.points {
            point.x = match grid_step {
                Some(step) => quantize_scalar(point.x + shift, step),
                None => point.x + shift,
            };
        }
    }
}

fn finalize_traced_draft(
    glyph: &str,
    contours: Vec<DrawingContour>,
    calibration: TraceCalibration,
    cell_bounds_px: [u32; 4],
    lsb: f64,
    rsb: f64,
    allow_off_grid_handles: bool,
    standard: crate::font::standard::DesignStandard,
    crop_gray: Option<&image::GrayImage>,
    invert: bool,
) -> TracedGlyphDraft {
    finalize_traced_draft_xy(
        glyph,
        contours,
        calibration,
        None,
        cell_bounds_px,
        lsb,
        rsb,
        allow_off_grid_handles,
        standard,
        crop_gray,
        invert,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal finalizer threading calibration, grid, and optional raster audit inputs"
)]
fn finalize_traced_draft_xy(
    glyph: &str,
    mut contours: Vec<DrawingContour>,
    mut calibration: TraceCalibration,
    font_units_per_pixel_x: Option<f64>,
    cell_bounds_px: [u32; 4],
    lsb: f64,
    rsb: f64,
    allow_off_grid_handles: bool,
    standard: crate::font::standard::DesignStandard,
    crop_gray: Option<&image::GrayImage>,
    invert: bool,
) -> TracedGlyphDraft {
    let is_font_garden = standard == crate::font::standard::DesignStandard::FontGarden;
    let width = if let Some((min_x, max_x)) = contours_x_bounds(&contours) {
        if is_font_garden {
            let target_lsb = quantize_scalar(lsb, 8.0);
            let dx = quantize_scalar(target_lsb - min_x, 2.0);
            shift_contours_x(&mut contours, dx, Some(2.0));
            calibration.font_x_at_left += dx;
            ((max_x + dx + rsb) / 8.0).round().max(1.0) * 8.0
        } else {
            let dx = if allow_off_grid_handles {
                if lsb.fract() == 0.0 && (lsb as i64) % 2 == 0 {
                    ((lsb - min_x) / 2.0).round() * 2.0
                } else {
                    (lsb - min_x).round()
                }
            } else {
                (lsb - min_x).round()
            };
            shift_contours_x(&mut contours, dx, (!allow_off_grid_handles).then_some(1.0));
            calibration.font_x_at_left += dx;
            (max_x + dx + rsb).round().max(1.0)
        }
    } else if is_font_garden {
        ((lsb + rsb) / 8.0).round().max(1.0) * 8.0
    } else {
        (lsb + rsb).round().max(1.0)
    };
    let fupp_x = font_units_per_pixel_x.unwrap_or(calibration.font_units_per_pixel);
    let curve_audit = match crop_gray {
        Some(crop) => {
            audit_contours_against_raster_xy(&contours, crop, calibration, fupp_x, invert)
        }
        None => audit_drawing_contours(&contours),
    };
    TracedGlyphDraft {
        glyph: glyph.to_owned(),
        contours,
        width,
        calibration,
        font_units_per_pixel_x,
        cell_bounds_px,
        curve_audit,
    }
}

/// Trace a single glyph image fitted into `[band_bottom, band_top]` and aligned to `lsb`.
pub fn trace_single_glyph_draft(
    image_bytes: &[u8],
    glyph: &str,
    options: &SingleTraceOptions,
) -> Result<TracedGlyphDraft, String> {
    trace_single_glyph_draft_with_quality(
        image_bytes,
        glyph,
        options,
        TraceQualityOptions::legacy_for_profile(options.profile),
    )
}

/// Trace a single glyph image with explicit curve-mode, valley-recovery, and fairing controls.
pub fn trace_single_glyph_draft_with_quality(
    image_bytes: &[u8],
    glyph: &str,
    options: &SingleTraceOptions,
    quality: TraceQualityOptions,
) -> Result<TracedGlyphDraft, String> {
    let band_height = options.band_top - options.band_bottom;
    if !options.band_bottom.is_finite() || !options.band_top.is_finite() || band_height <= 1.0 {
        return Err("band_top must be greater than band_bottom + 1".into());
    }
    let gray = decode_ink_gray(image_bytes, options.filter_colored_guides, options.invert)?;
    let bbox = ink_bbox(&gray, [0, 0, gray.width(), gray.height()], options.invert)
        .ok_or_else(|| "no ink pixels found in image".to_owned())?;
    let pad = 4_u32;
    let cx = bbox[0].saturating_sub(pad);
    let cy = bbox[1].saturating_sub(pad);
    let cw = (bbox[0] + bbox[2] + pad).min(gray.width()) - cx;
    let ch = (bbox[1] + bbox[3] + pad).min(gray.height()) - cy;
    let fupp = band_height / f64::from(bbox[3]);
    let ink_bottom_in_crop = f64::from((bbox[1] + bbox[3]) - cy);
    let target_px_y = ink_bottom_in_crop + options.band_bottom / fupp;
    let (pixel_baseline_y, font_baseline_y) = calibrated_vertical_placement(target_px_y, ch, fupp);
    let calibration = TraceCalibration {
        font_units_per_pixel: fupp,
        pixel_baseline_y,
        font_x_at_left: options.lsb - f64::from(bbox[0] - cx) * fupp,
        font_baseline_y,
    };
    let (contours, calibration, sub) = trace_cropped_cell(
        &gray,
        [cx, cy, cw, ch],
        calibration,
        options.profile,
        options.invert,
        quality,
    )?;
    Ok(finalize_traced_draft(
        glyph,
        contours,
        calibration,
        [cx, cy, cw, ch],
        options.lsb,
        options.rsb,
        quality.allow_off_grid_handles,
        quality.standard,
        Some(&sub),
        options.invert,
    ))
}

/// Trace the middle glyph of a calibrated 3-glyph strip `[left_ref] [target] [right_ref]`.
///
/// The flanking reference glyphs calibrate exact scale and baseline y automatically from
/// their known font-unit vertical bounds in the active master.
pub fn trace_calibrated_strip_draft(
    image_bytes: &[u8],
    glyph: &str,
    options: &StripTraceOptions,
) -> Result<TracedGlyphDraft, String> {
    trace_calibrated_strip_draft_with_quality(
        image_bytes,
        glyph,
        options,
        TraceQualityOptions::legacy_for_profile(options.profile),
    )
}

/// Trace the middle glyph of a calibrated 3-glyph strip with explicit curve-quality controls.
pub fn trace_calibrated_strip_draft_with_quality(
    image_bytes: &[u8],
    glyph: &str,
    options: &StripTraceOptions,
    quality: TraceQualityOptions,
) -> Result<TracedGlyphDraft, String> {
    let left_fu_h = options.left_reference.validate("left")?;
    let right_fu_h = options.right_reference.validate("right")?;
    let gray = decode_ink_gray(image_bytes, options.filter_colored_guides, options.invert)?;
    let [left_box, target_box, right_box] = segment_three_glyph_strip(&gray, options.invert)?;

    let fupp_left = left_fu_h / f64::from(left_box[3]);
    let fupp_right = right_fu_h / f64::from(right_box[3]);
    let fupp = 0.5 * (fupp_left + fupp_right);

    let baseline_left =
        f64::from(left_box[1] + left_box[3]) + options.left_reference.min_y / fupp_left;
    let baseline_right =
        f64::from(right_box[1] + right_box[3]) + options.right_reference.min_y / fupp_right;
    let strip_baseline_y = 0.5 * (baseline_left + baseline_right);

    let pad = 6_u32;
    let cx = target_box[0].saturating_sub(pad);
    let cy = target_box[1]
        .saturating_sub(pad)
        .min((strip_baseline_y.floor().max(0.0) as u32).saturating_sub(pad));
    let right_edge = (target_box[0] + target_box[2] + pad).min(gray.width());
    let bottom_edge = (target_box[1] + target_box[3] + pad)
        .max((strip_baseline_y.ceil().max(0.0) as u32).saturating_add(pad))
        .min(gray.height());
    let cw = right_edge.saturating_sub(cx);
    let ch = bottom_edge.saturating_sub(cy);

    let (pixel_baseline_y, font_baseline_y) =
        calibrated_vertical_placement(strip_baseline_y - f64::from(cy), ch, fupp);
    let calibration = TraceCalibration {
        font_units_per_pixel: fupp,
        pixel_baseline_y,
        font_x_at_left: options.lsb - f64::from(target_box[0].saturating_sub(cx)) * fupp,
        font_baseline_y,
    };
    let (contours, calibration, sub) = trace_cropped_cell(
        &gray,
        [cx, cy, cw, ch],
        calibration,
        options.profile,
        options.invert,
        quality,
    )?;
    Ok(finalize_traced_draft(
        glyph,
        contours,
        calibration,
        [cx, cy, cw, ch],
        options.lsb,
        options.rsb,
        quality.allow_off_grid_handles,
        quality.standard,
        Some(&sub),
        options.invert,
    ))
}

/// Batch-trace a grid contact sheet into one [`TracedGlyphDraft`] per requested cell.
pub fn trace_contact_sheet_drafts(
    image_bytes: &[u8],
    cells: &[SheetCellSpec],
    options: &ContactSheetTraceOptions,
) -> Result<Vec<TracedGlyphDraft>, String> {
    trace_contact_sheet_drafts_with_quality(
        image_bytes,
        cells,
        options,
        TraceQualityOptions::legacy_for_profile(options.profile),
    )
}

/// Batch-trace a grid contact sheet with explicit curve-quality controls.
pub fn trace_contact_sheet_drafts_with_quality(
    image_bytes: &[u8],
    cells: &[SheetCellSpec],
    options: &ContactSheetTraceOptions,
    quality: TraceQualityOptions,
) -> Result<Vec<TracedGlyphDraft>, String> {
    if options.rows == 0 || options.cols == 0 {
        return Err("contact sheet rows and cols must be at least 1".into());
    }
    if cells.is_empty() {
        return Err("contact sheet requires at least one cell mapping".into());
    }
    if !(0.05..=0.95).contains(&options.baseline_ratio)
        || !(0.05..=0.95).contains(&options.cap_height_ratio)
        || !options.cap_height.is_finite()
        || options.cap_height <= 1.0
    {
        return Err("invalid contact sheet metric ratios or cap height".into());
    }
    let gray = decode_ink_gray(image_bytes, options.filter_colored_guides, options.invert)?;
    let usable_w = gray
        .width()
        .saturating_sub(options.margin_px.saturating_mul(2));
    let usable_h = gray
        .height()
        .saturating_sub(options.margin_px.saturating_mul(2));
    if usable_w < options.cols || usable_h < options.rows {
        return Err("contact sheet image is too small for the requested grid and margin".into());
    }
    let cell_w = f64::from(usable_w) / f64::from(options.cols);
    let cell_h = f64::from(usable_h) / f64::from(options.rows);

    let cell_rect = |row: u32, col: u32| -> Result<[u32; 4], String> {
        if row >= options.rows || col >= options.cols {
            return Err(format!(
                "cell ({row}, {col}) is outside {}x{} grid",
                options.rows, options.cols
            ));
        }
        let x0 = options.margin_px + (f64::from(col) * cell_w).round() as u32;
        let y0 = options.margin_px + (f64::from(row) * cell_h).round() as u32;
        let x1 =
            (options.margin_px + (f64::from(col + 1) * cell_w).round() as u32).min(gray.width());
        let y1 =
            (options.margin_px + (f64::from(row + 1) * cell_h).round() as u32).min(gray.height());
        let ix0 = x0.saturating_add(options.cell_inset_px).min(x1);
        let iy0 = y0.saturating_add(options.cell_inset_px).min(y1);
        let ix1 = x1.saturating_sub(options.cell_inset_px).max(ix0);
        let iy1 = y1.saturating_sub(options.cell_inset_px).max(iy0);
        Ok([ix0, iy0, ix1 - ix0, iy1 - iy0])
    };

    // Derive per-cell scale & baseline either from an explicit reference cell in the sheet
    // or from the template's baseline_ratio and cap_height_ratio.
    let (fupp, rel_baseline_y) = if let Some((ref_r, ref_c, ref_bounds)) = options.reference_cell {
        let ref_fu_h = ref_bounds.validate("sheet reference")?;
        let rrect = cell_rect(ref_r, ref_c)?;
        let rbbox = ink_bbox(&gray, rrect, options.invert)
            .ok_or_else(|| format!("sheet reference cell ({ref_r}, {ref_c}) has no ink"))?;
        let fupp = ref_fu_h / f64::from(rbbox[3]);
        let baseline = f64::from((rbbox[1] + rbbox[3]) - rrect[1]) + ref_bounds.min_y / fupp;
        (fupp, baseline)
    } else {
        let inner_h = (cell_h - 2.0 * f64::from(options.cell_inset_px)).max(1.0);
        let fupp = options.cap_height / (inner_h * options.cap_height_ratio);
        let baseline = inner_h * options.baseline_ratio;
        (fupp, baseline)
    };

    let mut drafts = Vec::with_capacity(cells.len());
    for spec in cells {
        let rect = cell_rect(spec.row, spec.col)?;
        let Some(bbox) = ink_bbox(&gray, rect, options.invert) else {
            return Err(format!(
                "contact sheet cell ({}, {}) for '{}' contains no ink",
                spec.row, spec.col, spec.glyph
            ));
        };
        let (pixel_baseline_y, font_baseline_y) =
            calibrated_vertical_placement(rel_baseline_y, rect[3], fupp);
        let calibration = TraceCalibration {
            font_units_per_pixel: fupp,
            pixel_baseline_y,
            font_x_at_left: spec.lsb - f64::from(bbox[0].saturating_sub(rect[0])) * fupp,
            font_baseline_y,
        };
        let (contours, calibration, sub) = trace_cropped_cell(
            &gray,
            rect,
            calibration,
            options.profile,
            options.invert,
            quality,
        )?;
        drafts.push(finalize_traced_draft(
            &spec.glyph,
            contours,
            calibration,
            rect,
            spec.lsb,
            spec.rsb,
            quality.allow_off_grid_handles,
            quality.standard,
            Some(&sub),
            options.invert,
        ));
    }
    Ok(drafts)
}

/// De-haze JPEG background/ink compression noise (`<= 32 -> 0`, `>= 223 -> 255`) while keeping
/// smooth anti-aliased edge ramps intact for high-resolution restored masters.
fn dehaze_restored_master(gray: &mut image::GrayImage) {
    for pixel in gray.pixels_mut() {
        let v = f32::from(pixel.0[0]);
        let mapped = if v <= 32.0 {
            0_u8
        } else if v >= 223.0 {
            255_u8
        } else {
            (((v - 32.0) / (223.0 - 32.0)) * 255.0).round() as u8
        };
        pixel.0[0] = mapped;
    }
}

/// Trace one calibrated glyph crop from a specimen sheet with optional sibling-ink masking,
/// valley deconvolution (or a high-resolution restored master such as Nano Banana), and organic
/// G2 curve fairing.
pub fn trace_specimen_crop_draft(
    image_bytes: &[u8],
    glyph: &str,
    options: &SpecimenCropOptions,
) -> Result<TracedGlyphDraft, String> {
    use img2bez::image::imageops;

    if !options.px_per_upm.is_finite() || options.px_per_upm <= 0.0 {
        return Err("px_per_upm must be finite and positive".into());
    }
    if !options.pixel_baseline_y_in_sheet.is_finite() {
        return Err("pixel_baseline_y_in_sheet must be finite".into());
    }
    let fupp = 1.0 / options.px_per_upm;
    let gray = decode_ink_gray(image_bytes, options.filter_colored_guides, options.invert)?;
    let clamped_crop = clamp_crop_rect(options.crop_px, gray.width(), gray.height())?;
    let sub = mask_sibling_ink(
        &gray,
        clamped_crop,
        &options.sibling_boxes_px,
        options.invert,
    )?;
    let [_cx, cy, cw, ch] = clamped_crop;
    let bbox = ink_bbox(&sub, [0, 0, cw, ch], options.invert)
        .ok_or_else(|| format!("specimen crop for '{glyph}' contains no ink"))?;

    let rel_baseline_y = options.pixel_baseline_y_in_sheet - f64::from(cy);
    let (pixel_baseline_y, font_baseline_y) =
        calibrated_vertical_placement(rel_baseline_y, ch, fupp);
    let specimen_calibration = TraceCalibration {
        font_units_per_pixel: fupp,
        pixel_baseline_y,
        font_x_at_left: options.lsb - f64::from(bbox[0]) * fupp,
        font_baseline_y,
    };

    if let Some(restored_bytes) = options.restored_image_bytes.as_deref() {
        // Strip clipped neighbor-glyph slivers touching the raw crop's left/right borders
        // before deriving 50%-ink calibration bounds so leaked neighbor ink (e.g. `i` beside `j`)
        // cannot contaminate horizontal width or skew aspect ratio.
        let cleaned_raw = strip_border_sliver_components(&sub, options.invert);
        let raw_bbox = ink_bbox(&cleaned_raw, [0, 0, cw, ch], options.invert).unwrap_or(bbox);
        let (raw_top_px, raw_bot_px) =
            subpixel_50pct_y_bounds(&cleaned_raw, [0, 0, cw, ch], options.invert)
                .unwrap_or((f64::from(raw_bbox[1]), f64::from(raw_bbox[1] + raw_bbox[3])));
        let (raw_left_px, raw_right_px) =
            subpixel_50pct_x_bounds(&cleaned_raw, [0, 0, cw, ch], options.invert)
                .unwrap_or((f64::from(raw_bbox[0]), f64::from(raw_bbox[0] + raw_bbox[2])));
        let raw_max_y = (rel_baseline_y - raw_top_px) * fupp;
        let raw_min_y = (rel_baseline_y - raw_bot_px) * fupp;
        let raw_height_fu = (raw_max_y - raw_min_y).max(1.0);
        let raw_left_fu = specimen_calibration.font_x_at_left + raw_left_px * fupp;
        let mut raw_width_fu = ((raw_right_px - raw_left_px) * fupp).max(1.0);

        let mut restored_gray = decode_ink_gray(
            restored_bytes,
            options.filter_colored_guides,
            options.invert,
        )?;
        dehaze_restored_master(&mut restored_gray);
        let rbbox = ink_bbox(
            &restored_gray,
            [0, 0, restored_gray.width(), restored_gray.height()],
            options.invert,
        )
        .ok_or_else(|| format!("restored master image for '{glyph}' contains no ink"))?;
        let (r_top_px, r_bot_px) = subpixel_50pct_y_bounds(
            &restored_gray,
            [0, 0, restored_gray.width(), restored_gray.height()],
            options.invert,
        )
        .unwrap_or((f64::from(rbbox[1]), f64::from(rbbox[1] + rbbox[3])));
        let (r_left_px, r_right_px) = subpixel_50pct_x_bounds(
            &restored_gray,
            [0, 0, restored_gray.width(), restored_gray.height()],
            options.invert,
        )
        .unwrap_or((f64::from(rbbox[0]), f64::from(rbbox[0] + rbbox[2])));

        let pad = 12_u32;
        let rcx = rbbox[0].saturating_sub(pad);
        let rcy = rbbox[1].saturating_sub(pad);
        let rcw = (rbbox[0] + rbbox[2] + pad).min(restored_gray.width()) - rcx;
        let rch = (rbbox[1] + rbbox[3] + pad).min(restored_gray.height()) - rcy;
        let rsub = imageops::crop_imm(&restored_gray, rcx, rcy, rcw, rch).to_image();

        let restored_subpixel_h = (r_bot_px - r_top_px).max(1.0);
        let restored_subpixel_w = (r_right_px - r_left_px).max(1.0);
        let restored_ar = restored_subpixel_w / restored_subpixel_h;
        let raw_ar = raw_width_fu / raw_height_fu;
        if (raw_ar - restored_ar).abs() / restored_ar.max(1e-6) > 0.22 {
            raw_width_fu = raw_height_fu * restored_ar;
        }
        let rfupp_y = raw_height_fu / restored_subpixel_h;
        let rfupp_x = raw_width_fu / restored_subpixel_w;
        let rink_bot_in_crop = r_bot_px - f64::from(rcy);
        let (rpixel_baseline_y, rfont_baseline_y) =
            calibrated_vertical_placement(rink_bot_in_crop + raw_min_y / rfupp_y, rch, rfupp_y);
        let r_left_in_crop = r_left_px - f64::from(rcx);
        let rcal = TraceCalibration {
            font_units_per_pixel: rfupp_y,
            pixel_baseline_y: rpixel_baseline_y,
            font_x_at_left: raw_left_fu - r_left_in_crop * rfupp_x,
            font_baseline_y: rfont_baseline_y,
        };
        let x_reg = HorizontalRegistration {
            raw_left_fu,
            raw_width_fu,
            restored_left_in_crop_px: r_left_in_crop,
            restored_width_px: restored_subpixel_w,
        };
        let mut restored_quality = options.quality;
        restored_quality.recover_valleys = false;
        let (contours, mut returned_restored_cal, v_aff) = trace_cropped_subimage_registered(
            rsub.clone(),
            rcal,
            TraceProfile::Clean,
            options.invert,
            restored_quality,
            Some(x_reg),
        )?;
        if let Some(aff) = v_aff {
            returned_restored_cal.font_units_per_pixel *= aff.scale_y;
            returned_restored_cal.font_baseline_y =
                aff.new_min_y + (returned_restored_cal.font_baseline_y - aff.min_y) * aff.scale_y;
        }
        let fupp_x_opt = ((rfupp_x - returned_restored_cal.font_units_per_pixel).abs()
            > 1e-6 * returned_restored_cal.font_units_per_pixel)
            .then_some(rfupp_x);
        return Ok(finalize_traced_draft_xy(
            glyph,
            contours,
            returned_restored_cal,
            fupp_x_opt,
            [rcx, rcy, rcw, rch],
            options.lsb,
            options.rsb,
            options.quality.allow_off_grid_handles,
            options.quality.standard,
            Some(&rsub),
            options.invert,
        ));
    }

    let (mut contours, calibration) = trace_cropped_subimage(
        sub.clone(),
        specimen_calibration,
        options.profile,
        options.invert,
        options.quality,
    )?;
    // Prune tiny unmasked neighbor-glyph fragments clipped against the left/right crop border.
    if contours.len() > 1 {
        let crop_left = calibration.font_x_at_left;
        let crop_right = crop_left + f64::from(cw) * fupp;
        let border_tol = (2.0 * fupp).max(12.0);
        let bbox_of = |c: &DrawingContour| -> (f64, f64, f64) {
            let (mut x0, mut y0, mut x1, mut y1) = (
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            );
            for p in &c.points {
                x0 = x0.min(p.x);
                y0 = y0.min(p.y);
                x1 = x1.max(p.x);
                y1 = y1.max(p.y);
            }
            (x0, x1, ((x1 - x0).max(0.0)) * ((y1 - y0).max(0.0)))
        };
        let max_area = contours
            .iter()
            .map(|c| bbox_of(c).2)
            .fold(0.0_f64, f64::max);
        if max_area > 0.0 {
            let kept: Vec<DrawingContour> = contours
                .iter()
                .filter(|c| {
                    let (x0, x1, area) = bbox_of(c);
                    let touches_side_border =
                        x0 <= crop_left + border_tol || x1 >= crop_right - border_tol;
                    !(touches_side_border && area < 0.08 * max_area)
                })
                .cloned()
                .collect();
            if !kept.is_empty() {
                contours = kept;
            }
        }
    }
    Ok(finalize_traced_draft(
        glyph,
        contours,
        calibration,
        clamped_crop,
        options.lsb,
        options.rsb,
        options.quality.allow_off_grid_handles,
        options.quality.standard,
        Some(&sub),
        options.invert,
    ))
}

#[cfg(test)]
mod draft_tests {
    use super::*;
    use img2bez::image::{ImageFormat, Rgb, RgbImage};

    fn encode_rgb(img: &RgbImage) -> Vec<u8> {
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .expect("encode rgb png");
        out
    }

    fn fill_rect(img: &mut RgbImage, x0: u32, y0: u32, w: u32, h: u32, color: Rgb<u8>) {
        for y in y0..(y0 + h).min(img.height()) {
            for x in x0..(x0 + w).min(img.width()) {
                img.put_pixel(x, y, color);
            }
        }
    }

    fn y_bounds(contours: &[DrawingContour]) -> (f64, f64) {
        contours
            .iter()
            .flat_map(|c| &c.points)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
                (lo.min(p.y), hi.max(p.y))
            })
    }

    #[test]
    fn calibrated_strip_recovers_baseline_and_height_with_colored_guides() {
        // 300x140 image: 1 px = 10 font units. Baseline at y=110.
        // Left ref 'H': y=40..110 (70 px = 700 fu, baseline 0..700).
        // Target 'g'-like box: y=60..130 (500 fu down to -200 fu descender).
        // Right ref 'O': y=39..111 (72 px = 720 fu, -10..710).
        let mut img = RgbImage::from_pixel(300, 140, Rgb([255, 255, 255]));
        // Draw cyan baseline guide across entire image (should be filtered out).
        fill_rect(&mut img, 0, 110, 300, 2, Rgb([0, 210, 240]));
        fill_rect(&mut img, 20, 40, 44, 70, Rgb([0, 0, 0]));
        fill_rect(&mut img, 120, 60, 48, 70, Rgb([0, 0, 0]));
        fill_rect(&mut img, 224, 39, 50, 72, Rgb([0, 0, 0]));

        let draft = trace_calibrated_strip_draft(
            &encode_rgb(&img),
            "g",
            &StripTraceOptions {
                profile: TraceProfile::Clean,
                invert: false,
                filter_colored_guides: true,
                lsb: 50.0,
                rsb: 50.0,
                left_reference: ReferenceVerticalBounds {
                    min_y: 0.0,
                    max_y: 700.0,
                },
                right_reference: ReferenceVerticalBounds {
                    min_y: -10.0,
                    max_y: 710.0,
                },
            },
        )
        .expect("strip trace succeeds");

        assert_eq!(draft.glyph, "g");
        assert!(!draft.contours.is_empty());
        let (min_y, max_y) = y_bounds(&draft.contours);
        assert!(
            (min_y - (-200.0)).abs() <= 20.0,
            "expected descender near -200, got {min_y}"
        );
        assert!(
            (max_y - 500.0).abs() <= 20.0,
            "expected x-height near 500, got {max_y}"
        );
        assert!((draft.width - 580.0).abs() <= 30.0, "width {}", draft.width);
    }

    #[test]
    fn contact_sheet_batch_traces_multiple_cells_with_reference_cell_and_cyan_grid() {
        // 2x2 grid of 100x100 cells = 200x200 image.
        // Cyan grid lines + baseline at y=75 in each cell.
        let mut img = RgbImage::from_pixel(200, 200, Rgb([255, 255, 255]));
        fill_rect(&mut img, 99, 0, 2, 200, Rgb([0, 200, 255]));
        fill_rect(&mut img, 0, 99, 200, 2, Rgb([0, 200, 255]));
        fill_rect(&mut img, 0, 75, 200, 1, Rgb([0, 200, 255]));
        fill_rect(&mut img, 0, 175, 200, 1, Rgb([0, 200, 255]));

        // Cell (0,0) = reference 'H' (height 50px => 700 fu, baseline at y=75).
        fill_rect(&mut img, 25, 25, 40, 50, Rgb([0, 0, 0]));
        // Cell (0,1) = 'eng' (height 35px => ~490 fu, baseline y=75).
        fill_rect(&mut img, 125, 40, 38, 35, Rgb([0, 0, 0]));
        // Cell (1,0) = 'AE' (height 50px => ~700 fu, baseline y=175).
        fill_rect(&mut img, 20, 125, 56, 50, Rgb([0, 0, 0]));

        let drafts = trace_contact_sheet_drafts(
            &encode_rgb(&img),
            &[
                SheetCellSpec {
                    row: 0,
                    col: 1,
                    glyph: "eng".into(),
                    lsb: 48.0,
                    rsb: 48.0,
                },
                SheetCellSpec {
                    row: 1,
                    col: 0,
                    glyph: "AE".into(),
                    lsb: 56.0,
                    rsb: 56.0,
                },
            ],
            &ContactSheetTraceOptions {
                profile: TraceProfile::Clean,
                rows: 2,
                cols: 2,
                cell_inset_px: 4,
                reference_cell: Some((
                    0,
                    0,
                    ReferenceVerticalBounds {
                        min_y: 0.0,
                        max_y: 700.0,
                    },
                )),
                ..Default::default()
            },
        )
        .expect("contact sheet trace succeeds");

        assert_eq!(drafts.len(), 2);
        assert_eq!(drafts[0].glyph, "eng");
        assert_eq!(drafts[1].glyph, "AE");
        let (eng_lo, eng_hi) = y_bounds(&drafts[0].contours);
        assert!(eng_lo.abs() <= 25.0, "eng baseline {eng_lo}");
        assert!((eng_hi - 490.0).abs() <= 30.0, "eng top {eng_hi}");
        let (ae_lo, ae_hi) = y_bounds(&drafts[1].contours);
        assert!(ae_lo.abs() <= 25.0, "AE baseline {ae_lo}");
        assert!((ae_hi - 700.0).abs() <= 30.0, "AE top {ae_hi}");
    }

    #[test]
    fn organic_trace_recovers_mid_gray_diagonal_cut_in_notch_without_lines_or_kinks() {
        // Synthetic 72x78 low-resolution curved bowl with a blind 2px diagonal cut-in notch
        // filled with mid-gray (`luma = 120`) to simulate ink bleed across a tight valley.
        let mut img = image::GrayImage::from_pixel(72, 78, image::Luma([255_u8]));
        let cx = 36.0_f64;
        let cy = 38.0_f64;
        for y in 0..78_u32 {
            for x in 0..72_u32 {
                let dx = (f64::from(x) - cx) / 26.0;
                let dy = (f64::from(y) - cy) / 30.0;
                if dx * dx + dy * dy <= 1.0 {
                    img.put_pixel(x, y, image::Luma([0_u8]));
                }
            }
        }
        // Carve a blind diagonal cut-in valley from the bottom outer edge (x=36, y=68)
        // up-and-right into the solid bowl to (x=48, y=50) with mid-gray luma 120 (below Otsu 128).
        for step in 0..=40 {
            let t = f64::from(step) / 40.0;
            let vx = 36.0 + 12.0 * t;
            let vy = 69.0 - 19.0 * t;
            for oy in -1..=1_i32 {
                for ox in -1..=1_i32 {
                    let px = (vx.round() as i32 + ox).clamp(0, 71) as u32;
                    let py = (vy.round() as i32 + oy).clamp(0, 77) as u32;
                    let dist = (f64::from(px) - vx).hypot(f64::from(py) - vy);
                    if dist <= 1.15 {
                        img.put_pixel(px, py, image::Luma([120_u8]));
                    }
                }
            }
        }

        let mut bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .expect("encode synthetic arch png");

        let draft = trace_specimen_crop_draft(
            &bytes,
            "u",
            &SpecimenCropOptions {
                profile: TraceProfile::Wild,
                crop_px: [0, 0, 72, 78],
                pixel_baseline_y_in_sheet: 70.0,
                px_per_upm: 0.1286,
                lsb: 50.0,
                rsb: 50.0,
                quality: TraceQualityOptions {
                    recover_valleys: true,
                    ..TraceQualityOptions::specimen_default()
                },
                ..Default::default()
            },
        )
        .expect("organic specimen trace succeeds");

        assert!(
            !draft.contours.is_empty(),
            "expected traced contours for synthetic arch"
        );
        assert_eq!(
            draft.curve_audit.line_segment_count, 0,
            "organic trace must not emit straight line segments: {:?}",
            draft.curve_audit
        );
        assert_eq!(
            draft.curve_audit.kink_count, 0,
            "organic trace must have zero smooth kinks: {:?}",
            draft.curve_audit
        );
        assert_eq!(
            draft.curve_audit.bunched_node_count, 0,
            "organic trace must have zero bunched smooth nodes: {:?}",
            draft.curve_audit
        );
        assert_eq!(
            draft.curve_audit.non_hv_extrema_count, 0,
            "organic trace must lock all smooth H/V extrema: {:?}",
            draft.curve_audit
        );
        assert!(
            draft.curve_audit.corner_count >= 1,
            "organic trace should preserve sharp concave cut-in notch corner(s): {:?}",
            draft.curve_audit
        );
        assert_eq!(
            draft.curve_audit.self_intersection_count, 0,
            "organic trace must have zero self-intersections: {:?}",
            draft.curve_audit
        );
        // The blind notch tip at pixel y=50 maps to font y = (70 - 50) / 0.1286 ≈ 155 fu,
        // while the bowl bottom at y=68 maps to ~15 fu. Verify the contour penetrates deep
        // into the notch (y >= 95 fu inside the middle x span) rather than bridging across.
        let deep_notch_point = draft.contours.iter().flat_map(|c| &c.points).any(|p| {
            p.kind != DrawingPointType::Offcurve
                && p.x >= 200.0
                && p.x <= 420.0
                && p.y >= 95.0
                && p.y <= 240.0
        });
        assert!(
            deep_notch_point,
            "expected traced contour to reach deep into the diagonal cut-in notch"
        );
    }

    #[test]
    fn sibling_box_masking_removes_neighbor_ink_blob() {
        let mut img = image::GrayImage::from_pixel(110, 80, image::Luma([255_u8]));
        // Primary target glyph: solid circle centered at (38, 40), radius 20.
        for y in 0..80_u32 {
            for x in 0..110_u32 {
                let dx = f64::from(x) - 38.0;
                let dy = f64::from(y) - 40.0;
                if dx * dx + dy * dy <= 20.0 * 20.0 {
                    img.put_pixel(x, y, image::Luma([0_u8]));
                }
            }
        }
        // Neighbor glyph leaking into the right edge of the crop box [10, 10, 66, 60].
        for y in 18..62_u32 {
            for x in 68..88_u32 {
                img.put_pixel(x, y, image::Luma([0_u8]));
            }
        }
        let mut bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .expect("encode sibling sheet png");

        let masked = trace_specimen_crop_draft(
            &bytes,
            "o",
            &SpecimenCropOptions {
                crop_px: [10, 10, 66, 60],
                sibling_boxes_px: vec![[66, 14, 26, 52]],
                pixel_baseline_y_in_sheet: 62.0,
                px_per_upm: 0.1,
                ..Default::default()
            },
        )
        .expect("masked specimen trace succeeds");
        assert_eq!(
            masked.contours.len(),
            1,
            "neighbor ink inside sibling box should be masked out"
        );
    }

    #[test]
    fn subpixel_50pct_y_bounds_ignores_antialiased_halo_inflation() {
        // 40x80 image: true solid ink spans rows 20..60 (height 40.0 px),
        // with a 2-pixel gray anti-aliased halo (`luma = 170`, below `INK_LUMA_THRESHOLD = 180`)
        // on both top (rows 18..20) and bottom (rows 60..62).
        let mut img = image::GrayImage::from_pixel(40, 80, image::Luma([255_u8]));
        for y in 18..62_u32 {
            let luma = if !(20..60).contains(&y) { 170_u8 } else { 0_u8 };
            for x in 10..30_u32 {
                img.put_pixel(x, y, image::Luma([luma]));
            }
        }
        // `ink_bbox` includes the gray halo -> inflated 44 px height!
        let coarse = ink_bbox(&img, [0, 0, 40, 80], false).expect("coarse ink bbox");
        assert_eq!(coarse[3], 44);
        // `subpixel_50pct_y_bounds` finds the true luma=128 edge -> ~40.5 px (not 44 px).
        let (y_top, y_bot) =
            subpixel_50pct_y_bounds(&img, [0, 0, 40, 80], false).expect("subpixel bounds");
        assert!(
            (y_top - 19.75).abs() < 0.35,
            "expected top near 19.75, got {y_top}"
        );
        assert!(
            (y_bot - 60.25).abs() < 0.35,
            "expected bot near 60.25, got {y_bot}"
        );
        assert!(
            (y_bot - y_top - 40.5).abs() < 0.5,
            "expected height ~40.5 without halo inflation, got {}",
            y_bot - y_top
        );
    }

    #[test]
    fn metric_alignment_snaps_flat_tops_and_feet_without_flattening_round_overshoots() {
        // Two-stem flat-top U shape with rounded corners sitting slightly off x_height=528
        // (top ~540) and baseline=0 (bottom ~+4).
        let mut u_img = image::GrayImage::from_pixel(120, 120, image::Luma([255_u8]));
        let fill_rounded_rect =
            |img: &mut image::GrayImage, x0: i32, y0: i32, x1: i32, y1: i32, r: i32| {
                for y in y0..y1 {
                    for x in x0..x1 {
                        let cx = x.clamp(x0 + r, x1 - 1 - r);
                        let cy = y.clamp(y0 + r, y1 - 1 - r);
                        let dx = x - cx;
                        let dy = y - cy;
                        if dx * dx + dy * dy <= r * r {
                            img.put_pixel(x as u32, y as u32, image::Luma([0_u8]));
                        }
                    }
                }
            };
        fill_rounded_rect(&mut u_img, 20, 30, 44, 98, 5);
        fill_rounded_rect(&mut u_img, 76, 30, 100, 98, 5);
        fill_rounded_rect(&mut u_img, 20, 76, 100, 98, 5);
        let mut u_bytes = Vec::new();
        u_img
            .write_to(&mut Cursor::new(&mut u_bytes), ImageFormat::Png)
            .expect("encode U png");

        let mut quality = TraceQualityOptions::specimen_default();
        quality.target_x_height = Some(528.0);
        quality.target_cap_height = Some(720.0);
        let u_draft = trace_specimen_crop_draft(
            &u_bytes,
            "u",
            &SpecimenCropOptions {
                crop_px: [0, 0, 120, 120],
                pixel_baseline_y_in_sheet: 97.5,
                px_per_upm: 0.125, // 68 px * 8 = 544 fu (16 u above x_height=528)
                quality,
                ..Default::default()
            },
        )
        .expect("trace U");
        let (u_min_y, u_max_y) = y_bounds(&u_draft.contours);
        assert_eq!(u_draft.curve_audit.self_intersection_count, 0);
        assert_eq!(u_draft.curve_audit.non_hv_extrema_count, 0);
        assert!(
            (u_max_y - 528.0).abs() <= 1.0,
            "expected multi-stem top snapped to x_height=528, got {u_max_y}"
        );
        assert!(
            u_min_y.abs() <= 1.0,
            "expected flat bottom snapped to baseline=0, got {u_min_y}"
        );

        // Round ellipse 'o' with intentional ~12 u optical overshoot above x_height=528 and below 0.
        let mut o_img = image::GrayImage::from_pixel(120, 120, image::Luma([255_u8]));
        for y in 0..120_u32 {
            for x in 0..120_u32 {
                let dx = (f64::from(x) - 60.0) / 30.0;
                let dy = (f64::from(y) - 64.0) / 34.5;
                if dx * dx + dy * dy <= 1.0 {
                    o_img.put_pixel(x, y, image::Luma([0_u8]));
                }
            }
        }
        let mut o_bytes = Vec::new();
        o_img
            .write_to(&mut Cursor::new(&mut o_bytes), ImageFormat::Png)
            .expect("encode o png");
        let o_draft = trace_specimen_crop_draft(
            &o_bytes,
            "o",
            &SpecimenCropOptions {
                crop_px: [0, 0, 120, 120],
                pixel_baseline_y_in_sheet: 97.0,
                px_per_upm: 0.125,
                quality,
                ..Default::default()
            },
        )
        .expect("trace o");
        let (o_min_y, o_max_y) = y_bounds(&o_draft.contours);
        assert!(
            o_max_y >= 534.0,
            "expected round bowl to preserve top optical overshoot (>534), got {o_max_y}"
        );
        assert!(
            o_min_y <= -6.0,
            "expected round bowl to preserve bottom optical overshoot (<-6), got {o_min_y}"
        );
    }

    #[test]
    fn raised_glyph_crop_preserves_out_of_crop_baseline_offset() {
        // Hyphen crop (48x24 px at 10 fu/px = 480x240 fu) where ink sits at rows 6..16
        // and the sheet baseline is at sheet y = 56 while the crop starts at sheet y = 10
        // (`rel_baseline_y = 46.0 > ch = 24.0`).
        // Ink rows 6..16 lie 40..30 px above the baseline => font y = 300..400 fu (NOT y = 0!).
        let mut sheet = image::GrayImage::from_pixel(80, 70, image::Luma([255_u8]));
        for y in 16..26_u32 {
            for x in 20..52_u32 {
                sheet.put_pixel(x, y, image::Luma([0_u8]));
            }
        }
        let mut bytes = Vec::new();
        sheet
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .expect("encode hyphen sheet");

        let draft = trace_specimen_crop_draft(
            &bytes,
            "hyphen",
            &SpecimenCropOptions {
                crop_px: [12, 10, 48, 24],
                pixel_baseline_y_in_sheet: 56.0,
                px_per_upm: 0.1,
                ..Default::default()
            },
        )
        .expect("trace raised hyphen");
        let (min_y, max_y) = y_bounds(&draft.contours);
        assert!(
            (min_y - 300.0).abs() <= 20.0 && (max_y - 400.0).abs() <= 20.0,
            "expected raised hyphen near y=300..400, got {min_y}..{max_y}"
        );
        // Verify `layer_image_transform` places the 48x24 crop's ink rows (8..18 from crop bottom)
        // at the exact same font y (300..400).
        let xform = draft.layer_image_transform();
        let img_ink_bot = xform * kurbo::Point::new(0.0, 8.0);
        let img_ink_top = xform * kurbo::Point::new(0.0, 18.0);
        assert!(
            (img_ink_bot.y - 300.0).abs() <= 1.0 && (img_ink_top.y - 400.0).abs() <= 1.0,
            "expected underlay ink y=300..400, got {}..{}",
            img_ink_bot.y,
            img_ink_top.y
        );

        // Single-glyph mode with `band_bottom = 260, band_top = 340` must also stay raised.
        let single = trace_single_glyph_draft_with_quality(
            &bytes,
            "hyphen",
            &SingleTraceOptions {
                band_bottom: 260.0,
                band_top: 340.0,
                ..Default::default()
            },
            TraceQualityOptions::default(),
        )
        .expect("trace single raised hyphen");
        let (s_min_y, s_max_y) = y_bounds(&single.contours);
        assert!(
            (s_min_y - 260.0).abs() <= 20.0 && (s_max_y - 340.0).abs() <= 20.0,
            "expected single raised hyphen near y=260..340, got {s_min_y}..{s_max_y}"
        );
    }

    #[test]
    fn oversized_crop_downsampling_preserves_original_layer_image_transform() {
        // 800x800 crop (`640,000 > MAX_TRACE_IMAGE_PIXELS = 262,144`) at 1.0 fu/px, baseline y=680.
        // Ink fills x=200..600, y=160..680 => height 520 fu (y=0..520), width 400 fu.
        let mut big = image::GrayImage::from_pixel(800, 800, image::Luma([255_u8]));
        for y in 160..680_u32 {
            for x in 200..600_u32 {
                big.put_pixel(x, y, image::Luma([0_u8]));
            }
        }
        let mut bytes = Vec::new();
        big.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .expect("encode 800x800 png");

        let mut quality = TraceQualityOptions::specimen_default();
        quality.snap_to_metrics = false;
        let draft = trace_specimen_crop_draft(
            &bytes,
            "H",
            &SpecimenCropOptions {
                crop_px: [0, 0, 800, 800],
                pixel_baseline_y_in_sheet: 680.0,
                px_per_upm: 1.0,
                lsb: 64.0,
                rsb: 64.0,
                quality,
                ..Default::default()
            },
        )
        .expect("trace 800x800 crop");

        // Returned calibration must still describe the undownsampled 800x800 crop (`1.0 fu/px`),
        // NOT the ~2x downsampled ~512x512 internal bitmap!
        assert!(
            (draft.calibration.font_units_per_pixel - 1.0).abs() < 1e-6,
            "expected undownsampled fupp=1.0, got {}",
            draft.calibration.font_units_per_pixel
        );
        let (min_x, max_x) = contours_x_bounds(&draft.contours).expect("x bounds");
        let (min_y, max_y) = y_bounds(&draft.contours);
        let xform = draft.layer_image_transform();
        // In LayerImage space (origin at bottom-left of 800x800, y up), ink spans x=200..600,
        // y=(800-680)..(800-160) = 120..640.
        let img_bl = xform * kurbo::Point::new(200.0, 120.0);
        let img_tr = xform * kurbo::Point::new(600.0, 640.0);
        assert!(
            (img_bl.x - min_x).abs() <= 10.0 && (img_tr.x - max_x).abs() <= 10.0,
            "expected 800x800 underlay x ({}..{}) to match outline ({min_x}..{max_x})",
            img_bl.x,
            img_tr.x
        );
        assert!(
            (img_bl.y - min_y).abs() <= 10.0 && (img_tr.y - max_y).abs() <= 10.0,
            "expected 800x800 underlay y ({}..{}) to match outline ({min_y}..{max_y})",
            img_bl.y,
            img_tr.y
        );
    }

    #[test]
    fn restored_master_registers_both_horizontal_and_vertical_50pct_bounds() {
        // Raw crop (100x100 at 8 fu/px): ink x=20..60 (width 320 fu), y=25..85 (height 480 fu).
        let mut raw = image::GrayImage::from_pixel(100, 100, image::Luma([255_u8]));
        for y in 25..85_u32 {
            for x in 20..60_u32 {
                raw.put_pixel(x, y, image::Luma([0_u8]));
            }
        }
        let mut raw_bytes = Vec::new();
        raw.write_to(&mut Cursor::new(&mut raw_bytes), ImageFormat::Png)
            .expect("encode raw");

        // Restored master (400x400) deliberately stretched +15% wider in aspect ratio
        // (`w = 184 px, h = 240 px` instead of `160 x 240 px`) and shifted horizontally.
        let mut restored = image::GrayImage::from_pixel(400, 400, image::Luma([255_u8]));
        for y in 80..320_u32 {
            for x in 130..314_u32 {
                restored.put_pixel(x, y, image::Luma([0_u8]));
            }
        }
        let mut restored_bytes = Vec::new();
        restored
            .write_to(&mut Cursor::new(&mut restored_bytes), ImageFormat::Png)
            .expect("encode restored");

        let mut quality = TraceQualityOptions::specimen_default();
        quality.snap_to_metrics = false;
        let draft = trace_specimen_crop_draft(
            &raw_bytes,
            "n",
            &SpecimenCropOptions {
                crop_px: [0, 0, 100, 100],
                pixel_baseline_y_in_sheet: 85.0,
                px_per_upm: 0.125,
                lsb: 64.0,
                rsb: 64.0,
                quality,
                restored_image_bytes: Some(restored_bytes),
                ..Default::default()
            },
        )
        .expect("trace 2D-registered restored master");

        let (min_x, max_x) = contours_x_bounds(&draft.contours).expect("x bounds");
        assert!(
            (max_x - min_x - 320.0).abs() <= 8.0,
            "expected restored master horizontal width registered to 320 fu (not +15% = 368 fu), got {}",
            max_x - min_x
        );
        assert_eq!(
            draft.cell_bounds_px,
            [118, 68, 208, 264],
            "restored master draft must expose restored crop bounds for clean underlay embedding"
        );
        let xform = draft.layer_image_transform();
        let restored_left = (xform * kurbo::Point::new(12.0, 12.0)).x;
        let restored_right = (xform * kurbo::Point::new(196.0, 12.0)).x;
        assert!(
            (restored_left - min_x).abs() <= 6.0 && (restored_right - max_x).abs() <= 6.0,
            "expected restored underlay left ({restored_left} vs {min_x}) and right ({restored_right} vs {max_x}) edges aligned"
        );
        // All coordinates must be clean integers (or 0.5 fallback, zero 4-decimal `.0625` clutter).
        for pt in draft.contours.iter().flat_map(|c| &c.points) {
            assert_eq!(
                (pt.x * 2.0).fract(),
                0.0,
                "unexpected 4-decimal x coordinate {}",
                pt.x
            );
            assert_eq!(
                (pt.y * 2.0).fract(),
                0.0,
                "unexpected 4-decimal y coordinate {}",
                pt.y
            );
        }
    }

    #[test]
    fn inner_stem_crossbar_crotch_avoids_retrograde_hv_hook_and_uses_integer_coords() {
        // Synthetic `H`-like arch + vertical stem contour with two sharp (~80°–90°) concave
        // stem-to-arch junctions that previously produced 3.8u 90° horizontal hooks or gouged
        // the outer arch.
        let mut img = image::GrayImage::from_pixel(240, 260, image::Luma([255_u8]));
        // Left vertical stem x=45..85, y=25..235.
        for y in 25..235_u32 {
            for x in 45..85_u32 {
                img.put_pixel(x, y, image::Luma([0_u8]));
            }
        }
        // Top crossbar x=30..185, y=25..58.
        for y in 25..58_u32 {
            for x in 30..185_u32 {
                img.put_pixel(x, y, image::Luma([0_u8]));
            }
        }
        // Downward-sloping right arch leaving stem at y=75..112 and curving down to right leg.
        for x in 85..195_u32 {
            let t = f64::from(x - 85) / 110.0;
            let y_top = (76.0 + 92.0 * t * t) as u32;
            let y_bot = (112.0 + 118.0 * t * t).min(235.0) as u32;
            for y in y_top..y_bot {
                img.put_pixel(x, y, image::Luma([0_u8]));
            }
        }
        for y in 155..235_u32 {
            for x in 160..195_u32 {
                img.put_pixel(x, y, image::Luma([0_u8]));
            }
        }
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .expect("encode H crotch test");

        let draft = trace_single_glyph_draft_with_quality(
            &png,
            "H",
            &SingleTraceOptions {
                band_bottom: 0.0,
                band_top: 720.0,
                profile: TraceProfile::Clean,
                ..Default::default()
            },
            TraceQualityOptions::specimen_default(),
        )
        .expect("trace H crotch");

        assert!(
            draft.curve_audit.corner_count <= 5,
            "expected only sharp concave stem-crossbar corners (<= 5), got {}",
            draft.curve_audit.corner_count
        );
        assert_eq!(
            draft.curve_audit.self_intersection_count, 0,
            "expected zero self-intersections"
        );
        assert_eq!(draft.curve_audit.kink_count, 0, "expected zero G1 kinks");
        assert_eq!(
            draft.curve_audit.non_hv_extrema_count, 0,
            "expected zero non-H/V extrema"
        );
        assert_eq!(
            draft.curve_audit.bunched_node_count, 0,
            "expected zero bunched points"
        );
        for pt in draft.contours.iter().flat_map(|c| &c.points) {
            assert_eq!(
                pt.x.fract(),
                0.0,
                "expected clean integer x coordinate, got {}",
                pt.x
            );
            assert_eq!(
                pt.y.fract(),
                0.0,
                "expected clean integer y coordinate, got {}",
                pt.y
            );
            assert_eq!(
                (pt.x as i64).rem_euclid(2),
                0,
                "Font.Garden default trace must have zero odd x coordinates, got {}",
                pt.x
            );
            assert_eq!(
                (pt.y as i64).rem_euclid(2),
                0,
                "Font.Garden default trace must have zero odd y coordinates, got {}",
                pt.y
            );
        }
        assert_eq!(
            (draft.width as i64).rem_euclid(8),
            0,
            "Font.Garden advance width must be a multiple of 8, got {}",
            draft.width
        );
    }

    #[test]
    fn font_garden_and_design_styles_enforce_dyadic_grid_and_chamfers() {
        use crate::font::standard::{DesignStandard, DesignStyle};

        // Bold crisp rectangular stem with flat top/bottom and 90-degree corners.
        let mut rect = image::GrayImage::from_pixel(160, 180, image::Luma([255_u8]));
        for y in 20..160_u32 {
            for x in 30..120_u32 {
                rect.put_pixel(x, y, image::Luma([0_u8]));
            }
        }
        let mut png = Vec::new();
        rect.write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .expect("encode rect");

        for style in [
            DesignStyle::Organic,
            DesignStyle::Geometric,
            DesignStyle::Chamfered,
            DesignStyle::Monoline,
        ] {
            let mut quality = TraceQualityOptions::for_standard_and_style(
                DesignStandard::FontGarden,
                style,
                true,
            );
            quality.target_cap_height = Some(768.0);
            let draft = trace_specimen_crop_draft(
                &png,
                "I",
                &SpecimenCropOptions {
                    crop_px: [0, 0, 160, 180],
                    pixel_baseline_y_in_sheet: 160.0,
                    px_per_upm: 140.0 / 768.0,
                    lsb: 64.0,
                    rsb: 64.0,
                    quality,
                    ..Default::default()
                },
            )
            .expect("Font.Garden trace succeeds");

            assert!(!draft.contours.is_empty());
            assert_eq!(
                draft.curve_audit.kink_count, 0,
                "style {style} must have zero kinks: {:?}",
                draft.curve_audit
            );
            assert_eq!(
                draft.curve_audit.non_hv_extrema_count, 0,
                "style {style} must have zero non-H/V extrema: {:?}",
                draft.curve_audit
            );
            assert_eq!(
                (draft.width as i64).rem_euclid(8),
                0,
                "style {style} advance width must be a multiple of 8, got {}",
                draft.width
            );
            for pt in draft.contours.iter().flat_map(|c| &c.points) {
                assert_eq!(pt.x.fract(), 0.0, "style {style} non-integer x {}", pt.x);
                assert_eq!(pt.y.fract(), 0.0, "style {style} non-integer y {}", pt.y);
                assert_eq!(
                    (pt.x as i64).rem_euclid(2),
                    0,
                    "style {style} off_2 x {}",
                    pt.x
                );
                assert_eq!(
                    (pt.y as i64).rem_euclid(2),
                    0,
                    "style {style} off_2 y {}",
                    pt.y
                );
            }
        }

        // Verify `apply_dyadic_chamfers` cleanly bevels a sharp 90-degree outer rectangle.
        let sharp_rect = vec![DrawingContour {
            points: vec![
                DrawingPoint {
                    x: 64.0,
                    y: 0.0,
                    kind: DrawingPointType::Line,
                    smooth: false,
                },
                DrawingPoint {
                    x: 256.0,
                    y: 0.0,
                    kind: DrawingPointType::Line,
                    smooth: false,
                },
                DrawingPoint {
                    x: 256.0,
                    y: 768.0,
                    kind: DrawingPointType::Line,
                    smooth: false,
                },
                DrawingPoint {
                    x: 64.0,
                    y: 768.0,
                    kind: DrawingPointType::Line,
                    smooth: false,
                },
            ],
        }];
        let chamfered = apply_dyadic_chamfers(sharp_rect, 2.0, 16.0);
        assert_eq!(chamfered[0].points.len(), 8);
        for pt in &chamfered[0].points {
            assert_eq!((pt.x as i64).rem_euclid(2), 0);
            assert_eq!((pt.y as i64).rem_euclid(2), 0);
        }
    }

    #[test]
    fn specimen_default_uses_photo_profile_preserving_tiny_eyelets_and_low_node_counts() {
        let opts = SpecimenCropOptions::default();
        assert_eq!(opts.profile, TraceProfile::Photo);
        assert!(!opts.quality.recover_valleys);

        // Synthetic 96x104 low-res scan ring with a tiny 2.5-px decorative upper-left eyelet
        // touching near the left crop border (`x = 1..90`).
        let mut img = image::GrayImage::from_pixel(96, 104, image::Luma([255_u8]));
        for y in 8..96_u32 {
            for x in 1..90_u32 {
                let dx = (f64::from(x) - 46.0) / 42.0;
                let dy = (f64::from(y) - 52.0) / 44.0;
                let r2 = dx * dx + dy * dy;
                if (0.20..=1.0).contains(&r2) {
                    img.put_pixel(x, y, image::Luma([0_u8]));
                }
            }
        }
        // Carve a tiny 3x3 white eyelet inside the upper-left thick shoulder.
        for y in 23..26_u32 {
            for x in 17..20_u32 {
                img.put_pixel(x, y, image::Luma([255_u8]));
            }
        }
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .expect("encode eyelet ring");

        let draft = trace_specimen_crop_draft(
            &png,
            "O",
            &SpecimenCropOptions {
                crop_px: [0, 0, 96, 104],
                pixel_baseline_y_in_sheet: 96.0,
                px_per_upm: 88.0 / 768.0,
                ..Default::default()
            },
        )
        .expect("photo specimen trace succeeds");

        assert_eq!(
            draft.contours.len(),
            3,
            "expected outer + main counter + tiny 3px decorative eyelet, got {}",
            draft.contours.len()
        );
        assert_eq!(draft.curve_audit.corner_count, 0);
        assert_eq!(draft.curve_audit.self_intersection_count, 0);
        assert_eq!(draft.curve_audit.magic_triangle_violation_count, 0);
        assert_eq!(draft.curve_audit.kink_count, 0);
        assert_eq!(draft.curve_audit.non_hv_extrema_count, 0);
        assert!(
            draft.curve_audit.on_curve_count <= 24,
            "expected compact native img2bez node count (<= 24), got {}",
            draft.curve_audit.on_curve_count
        );
    }

    #[test]
    fn scan_specimen_overview_detects_two_lines_and_character_shapes() {
        let mut img = image::GrayImage::from_pixel(320, 140, image::Luma([255_u8]));
        // Line 1: 5 glyphs (height 24 px) at y = 20..44.
        for index in 0..5_u32 {
            let x0 = 20 + index * 48;
            for y in 20..44_u32 {
                for x in x0..x0 + 26 {
                    img.put_pixel(x, y, image::Luma([20_u8]));
                }
            }
        }
        // Line 2: 4 glyphs (height 24 px) at y = 84..108.
        for index in 0..4_u32 {
            let x0 = 28 + index * 54;
            for y in 84..108_u32 {
                for x in x0..x0 + 28 {
                    img.put_pixel(x, y, image::Luma([15_u8]));
                }
            }
        }
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .expect("encode synthetic specimen sheet");

        let summary = scan_specimen_overview(&png).expect("specimen overview scan succeeds");
        assert_eq!(summary.image_width_px, 320);
        assert_eq!(summary.image_height_px, 140);
        assert_eq!(summary.detected_lines, 2);
        assert_eq!(summary.estimated_glyphs, 9);
        assert_eq!(summary.median_line_height_px, 24);
        assert_eq!(summary.lines.len(), 2);
        assert_eq!(summary.lines[0].top_px, 20);
        assert_eq!(summary.lines[0].bottom_px, 44);
        assert_eq!(summary.lines[0].baseline_px, 44);
        assert_eq!(summary.lines[1].top_px, 84);
        assert_eq!(summary.lines[1].bottom_px, 108);
        assert_eq!(summary.char_boxes.len(), 9);
        assert_eq!(summary.char_boxes[0].rect_px, [20, 20, 26, 24]);
        assert_eq!(summary.char_boxes[0].line_index, 0);
        assert_eq!(summary.char_boxes[5].rect_px, [28, 84, 28, 24]);
        assert_eq!(summary.char_boxes[5].line_index, 1);
    }

    #[test]
    fn figure_eight_traces_clean_extrema_without_collapsed_handles_or_cheek_cutoff() {
        // Soft-scanned figure-8 (`88x112 px` at `~8.0 fu/px`): upper bowl + pinched waist + lower
        // bowl with two oval counters. Previously collapsed the upper-left cheek handle to `2 u`
        // vs `110 u` (`55:1` ratio) and sliced 35 units across the ink.
        let mut img = image::GrayImage::from_pixel(88, 112, image::Luma([255_u8]));
        for y in 0..112_u32 {
            for x in 0..88_u32 {
                let px = f64::from(x) + 0.5;
                let py = f64::from(y) + 0.5;
                let top_outer = ((px - 44.0) / 27.0).powi(2) + ((py - 31.0) / 21.0).powi(2) <= 1.0;
                let bot_outer = ((px - 44.0) / 31.0).powi(2) + ((py - 75.0) / 27.0).powi(2) <= 1.0;
                let top_hole = ((px - 44.0) / 14.5).powi(2) + ((py - 31.0) / 11.5).powi(2) <= 1.0;
                let bot_hole = ((px - 44.0) / 17.0).powi(2) + ((py - 75.0) / 15.0).powi(2) <= 1.0;
                if (top_outer || bot_outer) && !top_hole && !bot_hole {
                    img.put_pixel(x, y, image::Luma([18_u8]));
                }
            }
        }
        img = image::imageops::blur(&img, 0.7);
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .expect("encode figure-8 scan");

        let draft = trace_specimen_crop_draft(
            &png,
            "eight",
            &SpecimenCropOptions {
                crop_px: [0, 0, 88, 112],
                pixel_baseline_y_in_sheet: 102.0,
                px_per_upm: 0.125,
                lsb: 48.0,
                rsb: 48.0,
                ..Default::default()
            },
        )
        .expect("trace figure-8");

        assert_eq!(draft.contours.len(), 3, "expected outer + 2 counters");
        assert!(
            (15..=19).contains(&draft.curve_audit.on_curve_count),
            "expected compact ~16 extremum on-curve nodes on figure-8, got {} ({:?})",
            draft.curve_audit.on_curve_count,
            draft.curve_audit
        );
        assert_eq!(draft.curve_audit.corner_count, 0);
        assert_eq!(draft.curve_audit.self_intersection_count, 0);
        assert_eq!(draft.curve_audit.magic_triangle_violation_count, 0);
        assert_eq!(draft.curve_audit.kink_count, 0);
        assert_eq!(
            draft.curve_audit.collapsed_handle_count, 0,
            "figure-8 must have zero collapsed/lopsided handles: {:?}",
            draft.curve_audit
        );
        assert_eq!(
            draft.curve_audit.bunched_node_count, 0,
            "figure-8 must have zero bunched waist nodes: {:?}",
            draft.curve_audit
        );
        assert_eq!(
            draft.curve_audit.mismatch_segment_count, 0,
            "figure-8 must have zero segments cutting across cheek ink: {:?}",
            draft.curve_audit
        );
        assert!(
            draft.curve_audit.raster_iou_permille.unwrap_or(0) >= 940,
            "expected >= 94% raster IoU on figure-8, got {:?}",
            draft.curve_audit
        );

        // Also verify `audit_contours_against_raster` catches a deliberately broken 55:1 cheek
        // handle (`h1 = p0 - (0, 2)` and `h2` pulled onto the straight chord) slicing across
        // the figure-8 cheek!
        let mut broken = draft.contours.clone();
        if let Some(outer) = broken.first_mut() {
            let n = outer.points.len();
            if let Some(best_i) = (0..n)
                .filter(|&i| outer.points[i].kind != DrawingPointType::Offcurve)
                .min_by(|&a, &b| outer.points[a].x.total_cmp(&outer.points[b].x))
            {
                let (px, py) = (outer.points[best_i].x, outer.points[best_i].y);
                let h1_idx = (best_i + 1) % n;
                let h2_idx = (best_i + 2) % n;
                let p3_idx = (best_i + 3) % n;
                if outer.points[h1_idx].kind == DrawingPointType::Offcurve
                    && outer.points[h2_idx].kind == DrawingPointType::Offcurve
                {
                    let (p3x, p3y) = (outer.points[p3_idx].x, outer.points[p3_idx].y);
                    outer.points[h1_idx].x = px;
                    outer.points[h1_idx].y = py - 2.0;
                    outer.points[h2_idx].x = px + 0.75 * (p3x - px);
                    outer.points[h2_idx].y = py + 0.75 * (p3y - py);
                }
            }
        }
        let bad_audit = audit_contours_against_raster(&broken, &img, draft.calibration, false);
        assert!(
            bad_audit.collapsed_handle_count >= 1,
            "broken 2u handle must be flagged as collapsed: {bad_audit:?}"
        );
        assert!(
            bad_audit.mismatch_segment_count >= 1
                || bad_audit.max_boundary_error_units.unwrap_or(0) >= 16,
            "broken cheek chord must be flagged by raster boundary audit: {bad_audit:?}"
        );
    }

    #[test]
    fn restored_master_ignores_border_sliver_and_audit_catches_twisted_b_loop() {
        // 1. Raw crop (60x100 at 8 fu/px): narrow primary stem at x=22..44 (22 px = 176 fu),
        //    plus a 3px neighbor sliver touching the left crop edge x=0..3 (like `i` beside `j`).
        let mut raw = image::GrayImage::from_pixel(60, 100, image::Luma([255_u8]));
        for y in 20..88_u32 {
            for x in 22..44_u32 {
                raw.put_pixel(x, y, image::Luma([0_u8]));
            }
        }
        // Neighbor sliver touching x=0..3.
        for y in 25..75_u32 {
            for x in 0..3_u32 {
                raw.put_pixel(x, y, image::Luma([0_u8]));
            }
        }
        let mut raw_bytes = Vec::new();
        raw.write_to(&mut Cursor::new(&mut raw_bytes), ImageFormat::Png)
            .expect("encode raw with sliver");

        // Clean high-res restored master (200x360) with matching narrow stem aspect ratio.
        let mut restored = image::GrayImage::from_pixel(200, 360, image::Luma([255_u8]));
        for y in 40..312_u32 {
            for x in 56..144_u32 {
                restored.put_pixel(x, y, image::Luma([0_u8]));
            }
        }
        let mut restored_bytes = Vec::new();
        restored
            .write_to(&mut Cursor::new(&mut restored_bytes), ImageFormat::Png)
            .expect("encode clean restored");

        let mut quality = TraceQualityOptions::specimen_default();
        quality.snap_to_metrics = false;
        let draft = trace_specimen_crop_draft(
            &raw_bytes,
            "j",
            &SpecimenCropOptions {
                crop_px: [0, 0, 60, 100],
                pixel_baseline_y_in_sheet: 88.0,
                px_per_upm: 0.125,
                lsb: 48.0,
                rsb: 48.0,
                quality,
                restored_image_bytes: Some(restored_bytes),
                ..Default::default()
            },
        )
        .expect("trace restored j ignoring border sliver");

        let (min_x, max_x) = contours_x_bounds(&draft.contours).expect("x bounds");
        // Without border-sliver stripping, `raw_width` would inflate to 44*8 = 352 fu (2x too wide!).
        assert!(
            (max_x - min_x - 176.0).abs() <= 16.0,
            "expected sliver-stripped width ~176 fu (not inflated ~352 fu), got {}",
            max_x - min_x
        );
        assert_eq!(draft.curve_audit.self_intersection_count, 0);
        assert_eq!(draft.curve_audit.magic_triangle_violation_count, 0);

        // 2. Verify `audit_drawing_contours` flags `B`'s old twisted self-overlapping ear loop.
        let twisted = vec![DrawingContour {
            points: vec![
                DrawingPoint {
                    x: 64.0,
                    y: 696.0,
                    kind: DrawingPointType::Curve,
                    smooth: true,
                },
                DrawingPoint {
                    x: 64.0,
                    y: 624.0,
                    kind: DrawingPointType::Offcurve,
                    smooth: false,
                },
                DrawingPoint {
                    x: 220.0,
                    y: 598.0,
                    kind: DrawingPointType::Offcurve,
                    smooth: false,
                },
                DrawingPoint {
                    x: 220.0,
                    y: 558.0,
                    kind: DrawingPointType::Curve,
                    smooth: true,
                },
                DrawingPoint {
                    x: 220.0,
                    y: 518.0,
                    kind: DrawingPointType::Offcurve,
                    smooth: false,
                },
                DrawingPoint {
                    x: 220.0,
                    y: 658.0,
                    kind: DrawingPointType::Offcurve,
                    smooth: false,
                },
                DrawingPoint {
                    x: 220.0,
                    y: 618.0,
                    kind: DrawingPointType::Curve,
                    smooth: true,
                },
                DrawingPoint {
                    x: 220.0,
                    y: 480.0,
                    kind: DrawingPointType::Offcurve,
                    smooth: false,
                },
                DrawingPoint {
                    x: 218.0,
                    y: 380.0,
                    kind: DrawingPointType::Offcurve,
                    smooth: false,
                },
                DrawingPoint {
                    x: 218.0,
                    y: 258.0,
                    kind: DrawingPointType::Curve,
                    smooth: true,
                },
                DrawingPoint {
                    x: 218.0,
                    y: 180.0,
                    kind: DrawingPointType::Offcurve,
                    smooth: false,
                },
                DrawingPoint {
                    x: 500.0,
                    y: 180.0,
                    kind: DrawingPointType::Offcurve,
                    smooth: false,
                },
                DrawingPoint {
                    x: 600.0,
                    y: 258.0,
                    kind: DrawingPointType::Curve,
                    smooth: true,
                },
                DrawingPoint {
                    x: 680.0,
                    y: 330.0,
                    kind: DrawingPointType::Offcurve,
                    smooth: false,
                },
                DrawingPoint {
                    x: 680.0,
                    y: 650.0,
                    kind: DrawingPointType::Offcurve,
                    smooth: false,
                },
                DrawingPoint {
                    x: 600.0,
                    y: 720.0,
                    kind: DrawingPointType::Curve,
                    smooth: true,
                },
                DrawingPoint {
                    x: 450.0,
                    y: 760.0,
                    kind: DrawingPointType::Offcurve,
                    smooth: false,
                },
                DrawingPoint {
                    x: 64.0,
                    y: 760.0,
                    kind: DrawingPointType::Offcurve,
                    smooth: false,
                },
            ],
        }];
        let twisted_audit = audit_drawing_contours(&twisted);
        assert!(
            twisted_audit.self_intersection_count >= 1,
            "twisted B ear loop must trigger self_intersection_count >= 1: {twisted_audit:?}"
        );
        assert!(
            twisted_audit.magic_triangle_violation_count >= 1,
            "twisted B ear loop must trigger magic_triangle_violation_count >= 1: {twisted_audit:?}"
        );
    }
}
