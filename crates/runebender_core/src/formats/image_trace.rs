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
    /// Number of smooth points whose incoming and outgoing tangents differ by more than `2.0` degrees.
    pub kink_count: usize,
    /// Number of smooth points with a large curvature jump or uninflected curvature sign flip.
    pub g1_jump_count: usize,
    /// Number of adjacent smooth on-curve point pairs closer than `15.0` font units.
    pub bunched_node_count: usize,
    /// Number of smooth local X/Y extrema whose handles deviate from exact H/V by more than `0.5` font units.
    pub non_hv_extrema_count: usize,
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
    /// Cropped cell rectangle `[x, y, width, height]` in source image pixels.
    pub cell_bounds_px: [u32; 4],
    /// Geometric quality metrics computed on `contours`.
    pub curve_audit: CurveAuditReport,
}

impl TracedGlyphDraft {
    /// Affine transform placing the cropped cell PNG (`cell_bounds_px`) under the traced contours.
    pub fn layer_image_transform(&self) -> kurbo::Affine {
        let scale = self.calibration.font_units_per_pixel;
        let tx = self.calibration.font_x_at_left;
        let ty = self.calibration.font_baseline_y
            + scale * (self.calibration.pixel_baseline_y - f64::from(self.cell_bounds_px[3]));
        kurbo::Affine::new([scale, 0.0, 0.0, scale, tx, ty])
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

/// Fast ink-band summary extracted from a dropped specimen sheet before AI analysis begins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecimenScanSummary {
    /// Number of horizontal text-line bands detected in the specimen.
    pub detected_lines: usize,
    /// Estimated count of contiguous character shapes across all detected lines.
    pub estimated_glyphs: usize,
    /// Median height of detected text-line bands, scaled back to original image pixels.
    pub median_line_height_px: u32,
}

/// Scan a raster specimen sheet for horizontal text lines and character-shape count.
///
/// Large sheets are downscaled proportionally to a 1200-pixel maximum edge so the
/// scan completes in a few milliseconds on a background thread.
/// `median_line_height_px` is scaled back to the original image dimensions.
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
    let (working, height_scale) = if max_edge > MAX_SCAN_EDGE {
        let ratio = f64::from(MAX_SCAN_EDGE) / f64::from(max_edge);
        let scaled_w = ((f64::from(orig_width) * ratio).round() as u32).max(1);
        let scaled_h = ((f64::from(orig_height) * ratio).round() as u32).max(1);
        let resized = image::imageops::resize(
            &decoded,
            scaled_w,
            scaled_h,
            image::imageops::FilterType::Triangle,
        );
        (resized, f64::from(orig_height) / f64::from(scaled_h))
    } else {
        (decoded, 1.0)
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

    let mut run_widths: Vec<u32> = Vec::new();
    for &(start_y, end_y) in &bands {
        let mut current_run: Option<(u32, u32)> = None;
        for x in 0..width {
            let mut col_has_ink = false;
            for y in start_y..=end_y {
                if working.get_pixel(x, y).0[0] < SCAN_INK_LUMA {
                    col_has_ink = true;
                    break;
                }
            }
            if col_has_ink {
                match current_run {
                    Some((start, last)) if x == last + 1 => {
                        current_run = Some((start, x));
                    }
                    Some((start, last)) => {
                        let w = last - start + 1;
                        if w >= MIN_GLYPH_RUN_WIDTH_PX {
                            run_widths.push(w);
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

    let estimated_glyphs: usize = run_widths
        .iter()
        .map(|&w| {
            if f64::from(w) > typical_char_w * 1.55 {
                ((f64::from(w) / typical_char_w).round() as usize).max(1)
            } else {
                1
            }
        })
        .sum();

    let median_line_height_px = (median_scaled_h * height_scale).round() as u32;

    Ok(SpecimenScanSummary {
        detected_lines: bands.len(),
        estimated_glyphs,
        median_line_height_px,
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

    let h1 = p0 + t0 * alpha;
    let h2 = p3 + t1 * beta;
    let is_bunched_leg = s1.p0.distance(s1.p3) < 16.0 || s2.p0.distance(s2.p3) < 16.0;
    let chord = p0.distance(p3);
    if !is_bunched_leg && chord >= 55.0 {
        let min_h = (0.10 * chord).max(6.0);
        if alpha < min_h || beta < min_h {
            return None;
        }
        if alpha.max(beta) > 3.8 * alpha.min(beta).max(1e-6) {
            return None;
        }
    }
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
        let mut idx = 0;
        while idx < segs.len() {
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
) -> (Option<f64>, Option<f64>) {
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
        return (None, None);
    }

    let min_y = samples.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
    let max_y = samples
        .iter()
        .map(|p| p.y)
        .fold(f64::NEG_INFINITY, f64::max);
    let span_y = max_y - min_y;
    if !span_y.is_finite() || span_y < 32.0 {
        return (None, None);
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

    let bot_s2 = band_x_span(min_y - 0.5, min_y + 2.0);
    let bot_multi = has_disconnected_x_peaks(min_y - 0.5, min_y + 16.0);
    let snap_bottom = (-3.5..=14.0).contains(&min_y)
        || ((-18.0..-3.5).contains(&min_y) && is_flat_or_multi_band(bot_s2, bot_multi));
    let new_min_y = if snap_bottom { 0.0 } else { min_y };

    if !snap_top && !snap_bottom {
        return (None, None);
    }
    let new_span_y = new_max_y - new_min_y;
    let scale_y = new_span_y / span_y;
    if !(0.90..=1.10).contains(&scale_y) {
        return (None, None);
    }
    for contour in contours.iter_mut() {
        for pt in &mut contour.points {
            pt.y = new_min_y + (pt.y - min_y) * scale_y;
        }
    }
    (
        snap_bottom.then_some(new_min_y),
        snap_top.then_some(new_max_y),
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

/// Audit a glyph's contours for straight segments, sharp corners, G1 kinks, G2 curvature jumps,
/// bunched smooth nodes, and non-H/V extremum handles.
pub fn audit_drawing_contours(contours: &[DrawingContour]) -> CurveAuditReport {
    use crate::outline::curve_ops::{curvature_end, curvature_start};

    let mut report = CurveAuditReport {
        contour_count: contours.len(),
        ..Default::default()
    };

    for contour in contours {
        for point in &contour.points {
            if point.kind == DrawingPointType::Offcurve {
                report.off_curve_count += 1;
            } else {
                report.on_curve_count += 1;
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
        let n = segs.len();
        for i in 0..n {
            let prev = (i + n - 1) % n;
            let a = &segs[prev];
            let b = &segs[i];

            if b.start_smooth && segs[(i + 1) % n].start_smooth && b.p0.distance(b.p3) < 15.0 {
                report.bunched_node_count += 1;
            }

            if !b.start_smooth {
                continue;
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
            let denom = k_in.abs().max(k_out.abs()).max(1e-6);
            // Match `analysis::curve::G2_REL_TOL` (0.05 = 5% relative curvature jump).
            if diff / denom > 0.05 {
                report.g1_jump_count += 1;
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
    trace_cropped_subimage_registered(sub, calibration, profile, invert, quality, None)
}

fn trace_cropped_subimage_registered(
    mut sub: image::GrayImage,
    mut calibration: TraceCalibration,
    profile: TraceProfile,
    invert: bool,
    quality: TraceQualityOptions,
    mut x_reg: Option<HorizontalRegistration>,
) -> Result<(Vec<DrawingContour>, TraceCalibration), String> {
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
    let true_em_height = (f64::from(height) * calibration.font_units_per_pixel).max(16.0);

    let mut options = img2bez::TraceOptions::for_profile(profile.to_img2bez());
    options.verbose = false;
    options.invert = invert;
    options.em_height = true_em_height;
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
        options.pre_blur = (0.0038 * f64::from(orig_cw.max(orig_ch)).max(368.0)).clamp(1.35, 2.2);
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
    let round_immediately = !run_grid_snap && (!quality.allow_off_grid_handles || is_font_garden);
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

    let metric_y_clamp = if quality.snap_to_metrics {
        register_contours_to_metric_bands(
            &mut contours,
            quality.target_x_height,
            quality.target_cap_height,
            is_font_garden,
        )
    } else {
        (None, None)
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

    let generated = contours.iter().map(Into::into).collect::<Vec<_>>();
    crate::font::generated::validate_contours(&generated)
        .map_err(|error| format!("traced draft geometry: {error}"))?;
    Ok((contours, returned_calibration))
}

/// Crop a grayscale cell, downsample safely if it exceeds `img2bez` limits, and trace it.
fn trace_cropped_cell(
    gray: &image::GrayImage,
    crop: [u32; 4],
    calibration: TraceCalibration,
    profile: TraceProfile,
    invert: bool,
    quality: TraceQualityOptions,
) -> Result<(Vec<DrawingContour>, TraceCalibration), String> {
    use img2bez::image::imageops;

    let [cx, cy, cw, ch] = clamp_crop_rect(crop, gray.width(), gray.height())?;
    let sub = imageops::crop_imm(gray, cx, cy, cw, ch).to_image();
    trace_cropped_subimage(sub, calibration, profile, invert, quality)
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
    mut contours: Vec<DrawingContour>,
    mut calibration: TraceCalibration,
    cell_bounds_px: [u32; 4],
    lsb: f64,
    rsb: f64,
    allow_off_grid_handles: bool,
    standard: crate::font::standard::DesignStandard,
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
    let curve_audit = audit_drawing_contours(&contours);
    TracedGlyphDraft {
        glyph: glyph.to_owned(),
        contours,
        width,
        calibration,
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
    let (contours, calibration) = trace_cropped_cell(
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
    let (contours, calibration) = trace_cropped_cell(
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
        let (contours, calibration) = trace_cropped_cell(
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
        // Derive exact target font-unit 2D bounds `[raw_left_fu..raw_right_fu, raw_min_y..raw_max_y]`
        // from the calibrated specimen crop's 50%-coverage (`luma = 128`) sub-pixel edges so blurry
        // anti-aliased gray halos do not inflate height or shift horizontal alignment.
        let (raw_top_px, raw_bot_px) =
            subpixel_50pct_y_bounds(&sub, [0, 0, cw, ch], options.invert)
                .unwrap_or((f64::from(bbox[1]), f64::from(bbox[1] + bbox[3])));
        let (raw_left_px, raw_right_px) =
            subpixel_50pct_x_bounds(&sub, [0, 0, cw, ch], options.invert)
                .unwrap_or((f64::from(bbox[0]), f64::from(bbox[0] + bbox[2])));
        let raw_max_y = (rel_baseline_y - raw_top_px) * fupp;
        let raw_min_y = (rel_baseline_y - raw_bot_px) * fupp;
        let raw_height_fu = (raw_max_y - raw_min_y).max(1.0);
        let raw_left_fu = specimen_calibration.font_x_at_left + raw_left_px * fupp;
        let raw_width_fu = ((raw_right_px - raw_left_px) * fupp).max(1.0);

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
        let rfupp_y = raw_height_fu / restored_subpixel_h;
        let rink_bot_in_crop = r_bot_px - f64::from(rcy);
        let (rpixel_baseline_y, rfont_baseline_y) =
            calibrated_vertical_placement(rink_bot_in_crop + raw_min_y / rfupp_y, rch, rfupp_y);
        let rcal = TraceCalibration {
            font_units_per_pixel: rfupp_y,
            pixel_baseline_y: rpixel_baseline_y,
            font_x_at_left: options.lsb - f64::from(rbbox[0] - rcx) * rfupp_y,
            font_baseline_y: rfont_baseline_y,
        };
        let x_reg = HorizontalRegistration {
            raw_left_fu,
            raw_width_fu,
            restored_left_in_crop_px: r_left_px - f64::from(rcx),
            restored_width_px: restored_subpixel_w,
        };
        let mut restored_quality = options.quality;
        restored_quality.recover_valleys = false;
        let (contours, _) = trace_cropped_subimage_registered(
            rsub,
            rcal,
            TraceProfile::Clean,
            options.invert,
            restored_quality,
            Some(x_reg),
        )?;
        return Ok(finalize_traced_draft(
            glyph,
            contours,
            specimen_calibration,
            clamped_crop,
            options.lsb,
            options.rsb,
            options.quality.allow_off_grid_handles,
            options.quality.standard,
        ));
    }

    let (mut contours, calibration) = trace_cropped_subimage(
        sub,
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
        assert_eq!(
            draft.curve_audit.corner_count, 0,
            "organic trace must have zero sharp corners by default: {:?}",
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
        assert_eq!(u_draft.curve_audit.corner_count, 0);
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
        let xform = draft.layer_image_transform();
        let raw_left = (xform * kurbo::Point::new(20.0, 15.0)).x;
        let raw_right = (xform * kurbo::Point::new(60.0, 15.0)).x;
        assert!(
            (raw_left - min_x).abs() <= 6.0 && (raw_right - max_x).abs() <= 6.0,
            "expected both left ({raw_left} vs {min_x}) and right ({raw_right} vs {max_x}) edges aligned"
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

        assert_eq!(
            draft.curve_audit.corner_count, 0,
            "expected all-smooth outline"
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
        assert_eq!(summary.detected_lines, 2);
        assert_eq!(summary.estimated_glyphs, 9);
        assert_eq!(summary.median_line_height_px, 24);
    }
}
