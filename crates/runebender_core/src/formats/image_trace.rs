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
        cargo_lock_sha256: format!(
            "sha256:{:x}",
            Sha256::digest(include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../Cargo.lock"
            )))
        ),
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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
    (min_x < max_x && min_y < max_y).then_some([min_x, min_y, max_x - min_x, max_y - min_y])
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

/// Crop a grayscale cell, downsample safely if it exceeds `img2bez` limits, and trace it.
fn trace_cropped_cell(
    gray: &image::GrayImage,
    crop: [u32; 4],
    mut calibration: TraceCalibration,
    profile: TraceProfile,
    invert: bool,
) -> Result<(Vec<DrawingContour>, TraceCalibration), String> {
    use img2bez::PointKind;
    use img2bez::image::imageops;

    let [cx, cy, cw, ch] = crop;
    if cw == 0 || ch == 0 {
        return Err("empty trace crop region".into());
    }
    let mut sub = imageops::crop_imm(gray, cx, cy, cw, ch).to_image();
    let max_edge = cw.max(ch);
    let pixels = u64::from(cw) * u64::from(ch);
    if max_edge > MAX_TRACE_IMAGE_EDGE || pixels > MAX_TRACE_IMAGE_PIXELS {
        let edge_scale = f64::from(MAX_TRACE_IMAGE_EDGE) / f64::from(max_edge);
        let pixel_scale = (MAX_TRACE_IMAGE_PIXELS as f64 / pixels as f64).sqrt();
        let scale = edge_scale.min(pixel_scale).min(1.0);
        let new_w = ((f64::from(cw) * scale).floor() as u32).clamp(1, MAX_TRACE_IMAGE_EDGE);
        let new_h = ((f64::from(ch) * scale).floor() as u32).clamp(1, MAX_TRACE_IMAGE_EDGE);
        let actual_scale_y = f64::from(new_h) / f64::from(ch);
        sub = imageops::resize(&sub, new_w, new_h, imageops::FilterType::Triangle);
        calibration.font_units_per_pixel /= actual_scale_y;
        calibration.pixel_baseline_y *= actual_scale_y;
    }

    let mut png_bytes = Vec::new();
    sub.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .map_err(|error| format!("encode trace cell png: {error}"))?;

    let (width, height) = trace_image_dimensions(&png_bytes)?;
    calibration.validate(height)?;

    let mut options = img2bez::TraceOptions::for_profile(profile.to_img2bez());
    options.verbose = false;
    options.invert = invert;
    options.em_height = TRACE_EM_HEIGHT;
    if matches!(profile, TraceProfile::Clean) {
        options.mode = img2bez::TraceMode::SmoothG2;
    }
    let outline = img2bez::trace(&png_bytes, &options)
        .map_err(|error| format!("img2bez trace failed: {error}"))?;
    let _ = width;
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
                    x: point.x.round(),
                    y: point.y.round(),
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
        .map_err(|error| format!("traced draft geometry: {error}"))?;
    Ok((contours, calibration))
}

fn contours_x_bounds(contours: &[DrawingContour]) -> Option<(f64, f64)> {
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    for contour in contours {
        for point in &contour.points {
            min_x = min_x.min(point.x);
            max_x = max_x.max(point.x);
        }
    }
    (min_x.is_finite() && max_x.is_finite()).then_some((min_x, max_x))
}

fn shift_contours_x(contours: &mut [DrawingContour], dx: f64) {
    for contour in contours {
        for point in &mut contour.points {
            point.x = (point.x + dx).round();
        }
    }
}

/// Trace a single glyph image fitted into `[band_bottom, band_top]` and aligned to `lsb`.
pub fn trace_single_glyph_draft(
    image_bytes: &[u8],
    glyph: &str,
    options: &SingleTraceOptions,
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
    let pixel_baseline_y = ink_bottom_in_crop + options.band_bottom / fupp;
    let calibration = TraceCalibration {
        font_units_per_pixel: fupp,
        pixel_baseline_y: pixel_baseline_y.clamp(0.0, f64::from(ch)),
        font_x_at_left: options.lsb - f64::from(bbox[0] - cx) * fupp,
        font_baseline_y: 0.0,
    };
    let (mut contours, calibration) = trace_cropped_cell(
        &gray,
        [cx, cy, cw, ch],
        calibration,
        options.profile,
        options.invert,
    )?;
    let width = if let Some((min_x, max_x)) = contours_x_bounds(&contours) {
        let dx = options.lsb - min_x;
        shift_contours_x(&mut contours, dx);
        ((max_x - min_x) + options.lsb + options.rsb)
            .round()
            .max(1.0)
    } else {
        (options.lsb + options.rsb).round().max(1.0)
    };
    Ok(TracedGlyphDraft {
        glyph: glyph.to_owned(),
        contours,
        width,
        calibration,
        cell_bounds_px: [cx, cy, cw, ch],
    })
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

    let calibration = TraceCalibration {
        font_units_per_pixel: fupp,
        pixel_baseline_y: (strip_baseline_y - f64::from(cy)).clamp(0.0, f64::from(ch)),
        font_x_at_left: options.lsb - f64::from(target_box[0].saturating_sub(cx)) * fupp,
        font_baseline_y: 0.0,
    };
    let (mut contours, calibration) = trace_cropped_cell(
        &gray,
        [cx, cy, cw, ch],
        calibration,
        options.profile,
        options.invert,
    )?;
    let width = if let Some((min_x, max_x)) = contours_x_bounds(&contours) {
        let dx = options.lsb - min_x;
        shift_contours_x(&mut contours, dx);
        ((max_x - min_x) + options.lsb + options.rsb)
            .round()
            .max(1.0)
    } else {
        (options.lsb + options.rsb).round().max(1.0)
    };
    Ok(TracedGlyphDraft {
        glyph: glyph.to_owned(),
        contours,
        width,
        calibration,
        cell_bounds_px: [cx, cy, cw, ch],
    })
}

/// Batch-trace a grid contact sheet into one [`TracedGlyphDraft`] per requested cell.
pub fn trace_contact_sheet_drafts(
    image_bytes: &[u8],
    cells: &[SheetCellSpec],
    options: &ContactSheetTraceOptions,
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
        let calibration = TraceCalibration {
            font_units_per_pixel: fupp,
            pixel_baseline_y: rel_baseline_y.clamp(0.0, f64::from(rect[3])),
            font_x_at_left: spec.lsb - f64::from(bbox[0].saturating_sub(rect[0])) * fupp,
            font_baseline_y: 0.0,
        };
        let (mut contours, calibration) =
            trace_cropped_cell(&gray, rect, calibration, options.profile, options.invert)?;
        let width = if let Some((min_x, max_x)) = contours_x_bounds(&contours) {
            let dx = spec.lsb - min_x;
            shift_contours_x(&mut contours, dx);
            ((max_x - min_x) + spec.lsb + spec.rsb).round().max(1.0)
        } else {
            (spec.lsb + spec.rsb).round().max(1.0)
        };
        drafts.push(TracedGlyphDraft {
            glyph: spec.glyph.clone(),
            contours,
            width,
            calibration,
            cell_bounds_px: rect,
        });
    }
    Ok(drafts)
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
}
