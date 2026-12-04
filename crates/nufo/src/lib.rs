// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! NUFO: the source format of a neural font.
//!
//! A `.nufo` is a UFO directory whose glyphs are canvases, not glyphs.
//! A canvas is an open drawing for one family of related shapes, such as the basic forms of ba.
//! It holds samples: each sample is one connected piece of writing, anywhere on the canvas,
//! with its own text and labels that say which ink belongs to each letter.
//! A training run reads the samples straight from the source.
//!
//! A sample's label is a set of regions with owners, not a partition of its ink.
//! Two joined letters share the ink where their regions overlap.
//! One letter can own several regions: its body, its dots and its marks.
//! Regions and boundaries are stored as coordinates, so they survive a new trace.
//!
//! [`NeuralItem`] is the label of one canvas, stored in its glyph lib under [`NEURAL_ITEM_KEY`].
//! [`Source::load`] reads a whole `.nufo`, and [`training`] turns a sample into the ink each of
//! its letters owns.

// LINEBENDER LINT SET - lib.rs - v5
// See https://linebender.org/wiki/canonical-lints/
// These lints shouldn't apply to examples.
#![warn(clippy::print_stdout, clippy::print_stderr)]
// Targeting e.g. 32-bit means structs containing usize can give false positives for 64-bit.
#![cfg_attr(target_pointer_width = "64", warn(clippy::trivially_copy_pass_by_ref))]
// END LINEBENDER LINT SET
#![cfg_attr(docsrs, feature(doc_cfg))]

pub mod training;

pub use training::{LetterInk, TrainingError, TrainingSample};

/// File extension of a neural source directory. The directory is a UFO in every other way.
pub const EXTENSION: &str = "nufo";

use serde::{Deserialize, Serialize};

/// UFO glyph-lib key for the neural item of one glyph layer.
pub const NEURAL_ITEM_KEY: &str = "com.runebender.neuralItem";

/// One part of a sample's ink and the letters that own it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NeuralRegion {
    /// Indices of the owning letters, counted in characters of the sample's text.
    pub owners: Vec<u32>,
    /// Corners of a polygon in font units; the owners own the ink inside it.
    ///
    /// For a seed region the editor writes the piece's outline here, grown across its cuts
    /// by the overlap, so a reader needs no cutting of its own. Empty for an older seed
    /// region, which then owns the whole contour around its seed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub polygon: Vec<[f64; 2]>,
    /// A point inside the piece of ink the owners own: the sample's contour around it, cut
    /// by the sample's cuts. Version two wrote this as `contour_at`.
    #[serde(default, alias = "contour_at", skip_serializing_if = "Option::is_none")]
    pub seed: Option<[f64; 2]>,
}

impl NeuralRegion {
    /// The polygon as a closed path; empty for a contour region.
    pub fn polygon_path(&self) -> kurbo::BezPath {
        polygon_path(&self.polygon)
    }
}

/// A closed path through polygon corners; empty for no corners.
pub fn polygon_path(corners: &[[f64; 2]]) -> kurbo::BezPath {
    let mut path = kurbo::BezPath::new();
    for (index, corner) in corners.iter().enumerate() {
        let point = kurbo::Point::new(corner[0], corner[1]);
        if index == 0 {
            path.move_to(point);
        } else {
            path.line_to(point);
        }
    }
    if !corners.is_empty() {
        path.close_path();
    }
    path
}

/// One connected piece of writing on a canvas, with its text and its letter labels.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NeuralSample {
    /// A loose loop around the sample's ink, in font units.
    pub boundary: Vec<[f64; 2]>,
    /// The Unicode text the ink spells, in logical order.
    #[serde(default)]
    pub text: String,
    /// Lines across the ink where one letter ends and the next begins, each two points in
    /// font units. They split the sample's contours into pieces that seeds name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cuts: Vec<[[f64; 2]; 2]>,
    /// Labeled regions; they can overlap and need not cover the ink.
    #[serde(default)]
    pub regions: Vec<NeuralRegion>,
}

impl NeuralSample {
    /// The boundary as a closed path.
    pub fn boundary_path(&self) -> kurbo::BezPath {
        polygon_path(&self.boundary)
    }

    /// The letters that can own ink: every character of the text that is not white space.
    ///
    /// Each entry is the character's index in the text and the character.
    pub fn letters(&self) -> Vec<(u32, char)> {
        self.text
            .chars()
            .enumerate()
            .filter(|(_, c)| !c.is_whitespace())
            .filter_map(|(index, c)| Some((u32::try_from(index).ok()?, c)))
            .collect()
    }

    /// Indices of the regions owned by the letter at `index`.
    pub fn regions_of(&self, index: u32) -> impl Iterator<Item = usize> + '_ {
        self.regions
            .iter()
            .enumerate()
            .filter(move |(_, region)| region.owners.contains(&index))
            .map(|(position, _)| position)
    }

    /// Letters that own no region yet.
    pub fn unlabeled(&self) -> Vec<(u32, char)> {
        self.letters()
            .into_iter()
            .filter(|(index, _)| self.regions_of(*index).next().is_none())
            .collect()
    }

    /// Drop owners that fall outside a changed text, and regions left with none.
    ///
    /// Returns how many regions were removed.
    pub fn retain_valid_owners(&mut self) -> usize {
        let length = self.text.chars().count();
        let before = self.regions.len();
        for region in &mut self.regions {
            region.owners.retain(|owner| (*owner as usize) < length);
        }
        self.regions.retain(|region| !region.owners.is_empty());
        before - self.regions.len()
    }

    /// The contours of a canvas that belong to this sample: those mostly inside its boundary.
    pub fn contours_in<'a>(
        &self,
        contours: &'a [kurbo::BezPath],
    ) -> impl Iterator<Item = (usize, &'a kurbo::BezPath)> + 'a {
        use kurbo::Shape as _;
        let boundary = self.boundary_path();
        contours.iter().enumerate().filter(move |(_, contour)| {
            let mut inside = 0;
            let mut total = 0;
            for element in contour.elements() {
                if let Some(point) = element.end_point() {
                    total += 1;
                    inside += usize::from(boundary.contains(point));
                }
            }
            total > 0 && inside * 2 > total
        })
    }

    fn validate(&self) -> Result<(), SampleError> {
        let length = self.text.chars().count();
        if length > 4096 || self.regions.len() > 4096 {
            return Err(SampleError::TooManyLabels);
        }
        if self.boundary.len() < 3 || self.boundary.len() > 4096 {
            return Err(SampleError::BoundarySize);
        }
        if !self.boundary.iter().copied().all(finite) {
            return Err(SampleError::BoundaryCoordinate);
        }
        if self.cuts.len() > 4096 || !self.cuts.iter().flatten().copied().all(finite) {
            return Err(SampleError::InvalidCuts);
        }
        for region in &self.regions {
            if region.owners.is_empty()
                || region.owners.iter().any(|owner| *owner as usize >= length)
            {
                return Err(SampleError::InvalidOwner);
            }
            let polygon = !region.polygon.is_empty();
            if !polygon && region.seed.is_none() {
                return Err(SampleError::MissingRegionGeometry);
            }
            if polygon && (region.polygon.len() < 3 || region.polygon.len() > 4096) {
                return Err(SampleError::RegionSize);
            }
            if !region.polygon.iter().copied().all(finite) || !region.seed.into_iter().all(finite) {
                return Err(SampleError::RegionCoordinate);
            }
        }
        Ok(())
    }
}

fn finite(point: [f64; 2]) -> bool {
    point
        .into_iter()
        .all(|value| value.is_finite() && value.abs() <= 1_000_000.0)
}

/// The samples of one canvas.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NeuralItem {
    /// Schema version. Version three adds cuts and seeds; version two reads as three.
    pub version: u32,
    /// The canvas's samples, in the order they were made.
    pub samples: Vec<NeuralSample>,
}

impl Default for NeuralItem {
    fn default() -> Self {
        Self {
            version: 3,
            samples: Vec::new(),
        }
    }
}

/// Version one held one text for the whole canvas; it reads as a canvas with no samples, since
/// it has no boundary to place a sample by.
#[derive(Deserialize)]
struct LegacyItem {
    version: u32,
}

/// A neural sample violates a schema or geometry limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SampleError {
    /// The sample has too many characters or regions.
    TooManyLabels,
    /// The boundary does not have a supported number of corners.
    BoundarySize,
    /// A boundary coordinate is non-finite or out of bounds.
    BoundaryCoordinate,
    /// The sample has too many cuts or an invalid cut coordinate.
    InvalidCuts,
    /// A region has no owner or refers to a character outside the sample.
    InvalidOwner,
    /// A region has neither a polygon nor a seed.
    MissingRegionGeometry,
    /// A region polygon does not have a supported number of corners.
    RegionSize,
    /// A region coordinate is non-finite or out of bounds.
    RegionCoordinate,
}

impl std::fmt::Display for SampleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TooManyLabels => "too many characters or regions in a neural sample",
            Self::BoundarySize => "a neural sample boundary needs 3 to 4096 corners",
            Self::BoundaryCoordinate => {
                "a neural sample boundary has a nonfinite or unbounded corner"
            }
            Self::InvalidCuts => "a neural sample has too many cuts or a nonfinite cut",
            Self::InvalidOwner => "a neural region names a letter outside its sample's text",
            Self::MissingRegionGeometry => "a neural region needs a polygon or a seed",
            Self::RegionSize => "a neural region polygon needs 3 to 4096 corners",
            Self::RegionCoordinate => "a neural region has a nonfinite or unbounded coordinate",
        })
    }
}

impl std::error::Error for SampleError {}

/// Validation or I/O failure for a neural font source.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NufoError {
    /// The operating system could not access a source path.
    Io {
        /// The path involved.
        path: std::path::PathBuf,
        /// The filesystem error kind.
        kind: std::io::ErrorKind,
        /// The filesystem error message.
        reason: String,
    },
    /// The UFO source could not be read.
    Source {
        /// Location of the UFO.
        path: std::path::PathBuf,
        /// Error reported by the UFO codec.
        reason: String,
    },
    /// Invalid neural metadata attached to a glyph.
    Canvas {
        /// Glyph whose neural metadata was invalid.
        glyph: String,
        /// Cause in the metadata schema.
        source: Box<Self>,
    },
    /// The stored property list could not decode as a neural item.
    UnreadableItem,
    /// The stored item declares a version the codec cannot read.
    UnsupportedVersion(u32),
    /// The canvas contains more samples than can be validated safely.
    TooManySamples,
    /// One bounded sample failed validation.
    InvalidSample {
        /// Index in the canvas's sample list.
        index: usize,
        /// The first schema or geometry validation failure.
        source: SampleError,
    },
}

impl std::fmt::Display for NufoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Source { path, reason } | Self::Io { path, reason, .. } => {
                write!(f, "{}: {reason}", path.display())
            }
            Self::Canvas { glyph, source } => write!(f, "{glyph}: {source}"),
            Self::UnreadableItem => f.write_str("unreadable neural item"),
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported neural item version {version}")
            }
            Self::TooManySamples => f.write_str("too many samples in a neural item"),
            Self::InvalidSample { source, .. } => source.fmt(f),
        }
    }
}

impl std::error::Error for NufoError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Canvas { source, .. } => Some(source.as_ref()),
            Self::InvalidSample { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl From<NufoError> for String {
    fn from(error: NufoError) -> Self {
        error.to_string()
    }
}

impl NeuralItem {
    /// Decode a stored item, reading a version one item as an empty canvas.
    pub fn from_value(value: &plist::Value) -> Result<Self, NufoError> {
        if let Ok(item) = plist::from_value::<Self>(value) {
            item.validate()?;
            return Ok(item);
        }
        match plist::from_value::<LegacyItem>(value) {
            Ok(LegacyItem { version: 1 }) => Ok(Self::default()),
            _ => Err(NufoError::UnreadableItem),
        }
    }

    /// Whether the canvas has no samples, so its key can be removed.
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// Validate the schema and every sample.
    ///
    /// At most 4096 samples are accepted; each sample has the limits of its own validation.
    pub fn validate(&self) -> Result<(), NufoError> {
        if !matches!(self.version, 2 | 3) {
            return Err(NufoError::UnsupportedVersion(self.version));
        }
        if self.samples.len() > 4096 {
            return Err(NufoError::TooManySamples);
        }
        self.samples
            .iter()
            .enumerate()
            .try_for_each(|(index, sample)| {
                sample
                    .validate()
                    .map_err(|source| NufoError::InvalidSample { index, source })
            })
    }
}

/// One canvas of a source: its name, its contours, and its samples.
#[derive(Clone, Debug)]
pub struct Canvas {
    /// The glyph name, such as `ba-basic`.
    pub name: String,
    /// Every contour of the canvas, in font units.
    pub contours: Vec<kurbo::BezPath>,
    /// The canvas's samples and their labels.
    pub item: NeuralItem,
}

/// A neural source read from disk.
#[derive(Clone, Debug)]
pub struct Source {
    /// Units per em of the source.
    pub units_per_em: f64,
    /// The canvases of the default layer, in glyph order.
    pub canvases: Vec<Canvas>,
}

impl Source {
    /// Read a `.nufo` directory.
    ///
    /// A canvas with an unreadable label is an error, not an empty canvas: training on a
    /// source must not quietly skip work.
    pub fn load(path: &std::path::Path) -> Result<Self, NufoError> {
        use norad::error::FontLoadError;
        let font = norad::Font::load(path).map_err(|error| match error {
            FontLoadError::AccessUfoDir(source) | FontLoadError::FeatureFile(source) => {
                NufoError::Io {
                    path: path.to_owned(),
                    kind: source.kind(),
                    reason: source.to_string(),
                }
            }
            other => NufoError::Source {
                path: path.to_owned(),
                reason: other.to_string(),
            },
        })?;
        let units_per_em = font
            .font_info
            .units_per_em
            .map_or(1000.0, |value| value.as_f64());
        let mut canvases = Vec::new();
        for glyph in font.default_layer().iter() {
            let item = match glyph.lib.get(NEURAL_ITEM_KEY) {
                Some(value) => {
                    NeuralItem::from_value(value).map_err(|error| NufoError::Canvas {
                        glyph: glyph.name().to_string(),
                        source: Box::new(error),
                    })?
                }
                None => NeuralItem::default(),
            };
            canvases.push(Canvas {
                name: glyph.name().to_string(),
                contours: glyph.contours.iter().map(contour_path).collect(),
                item,
            });
        }
        canvases.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Self {
            units_per_em,
            canvases,
        })
    }
}

/// Convert a UFO contour to its line, quadratic, and cubic segments, preserving closure.
pub fn contour_path(contour: &norad::Contour) -> kurbo::BezPath {
    let points = &contour.points;
    let mut path = kurbo::BezPath::new();
    if points.is_empty() {
        return path;
    }
    let point = |index: usize| {
        let p = &points[index % points.len()];
        kurbo::Point::new(p.x, p.y)
    };
    let Some(start) = points
        .iter()
        .position(|p| p.typ != norad::PointType::OffCurve)
    else {
        // A quadratic contour may store only its controls. Each adjacent pair has an
        // implied on-curve point halfway between them, including across the seam.
        path.move_to(point(points.len() - 1).midpoint(point(0)));
        for index in 0..points.len() {
            let control = point(index);
            path.quad_to(control, control.midpoint(point(index + 1)));
        }
        path.close_path();
        return path;
    };
    path.move_to(point(start));
    let closed = contour.is_closed();
    let mut pending: Vec<kurbo::Point> = Vec::new();
    for step in 1..(points.len() + usize::from(closed)) {
        let index = (start + step) % points.len();
        let p = &points[index];
        match p.typ {
            norad::PointType::OffCurve => pending.push(point(index)),
            norad::PointType::Curve => {
                match pending.as_slice() {
                    [a, b] => path.curve_to(*a, *b, point(index)),
                    [a] => path.quad_to(*a, point(index)),
                    _ => path.line_to(point(index)),
                }
                pending.clear();
            }
            norad::PointType::QCurve => {
                for pair in pending.windows(2) {
                    let mid = pair[0].midpoint(pair[1]);
                    path.quad_to(pair[0], mid);
                }
                match pending.last() {
                    Some(last) => path.quad_to(*last, point(index)),
                    None => path.line_to(point(index)),
                }
                pending.clear();
            }
            _ => {
                path.line_to(point(index));
                pending.clear();
            }
        }
    }
    if closed {
        path.close_path();
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contour_conversion_keeps_open_endpoints_and_implied_quadratics() {
        use kurbo::{PathEl, Point};
        use norad::{Contour, ContourPoint, PointType};

        let point = |x, y, typ| ContourPoint::new(x, y, typ, false, None, None);
        let open = Contour::new(
            vec![
                point(0.0, 0.0, PointType::Move),
                point(10.0, 0.0, PointType::Line),
            ],
            None,
        );
        assert_eq!(
            contour_path(&open).elements(),
            &[
                PathEl::MoveTo(Point::ZERO),
                PathEl::LineTo(Point::new(10.0, 0.0)),
            ]
        );

        let controls = [(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)];
        let closed = Contour::new(
            controls
                .map(|(x, y)| point(x, y, PointType::OffCurve))
                .to_vec(),
            None,
        );
        assert_eq!(
            contour_path(&closed).elements(),
            &[
                PathEl::MoveTo(Point::new(0.0, 10.0)),
                PathEl::QuadTo(Point::ZERO, Point::new(10.0, 0.0)),
                PathEl::QuadTo(Point::new(20.0, 0.0), Point::new(20.0, 10.0)),
                PathEl::QuadTo(Point::new(20.0, 20.0), Point::new(10.0, 20.0)),
                PathEl::QuadTo(Point::new(0.0, 20.0), Point::new(0.0, 10.0)),
                PathEl::ClosePath,
            ]
        );
    }

    fn square(x: f64, owner: u32) -> NeuralRegion {
        NeuralRegion {
            owners: vec![owner],
            polygon: vec![[x, 0.0], [x + 100.0, 0.0], [x + 100.0, 100.0], [x, 100.0]],
            seed: None,
        }
    }

    fn sample(text: &str) -> NeuralSample {
        NeuralSample {
            cuts: Vec::new(),
            boundary: vec![
                [-50.0, -50.0],
                [400.0, -50.0],
                [400.0, 200.0],
                [-50.0, 200.0],
            ],
            text: text.into(),
            regions: Vec::new(),
        }
    }

    #[test]
    fn letters_skip_spaces_and_keep_text_indices() {
        let sample = sample("ab c");
        assert_eq!(sample.letters(), vec![(0, 'a'), (1, 'b'), (3, 'c')]);
        assert_eq!(sample.unlabeled().len(), 3);
    }

    #[test]
    fn regions_validate_owners_shape_and_coordinates() {
        let mut item = NeuralItem {
            samples: vec![sample("ab")],
            ..NeuralItem::default()
        };
        item.samples[0].regions = vec![square(0.0, 0), square(50.0, 1)];
        assert_eq!(item.validate(), Ok(()));
        assert!(item.samples[0].unlabeled().is_empty());

        let region = &mut item.samples[0].regions[1];
        region.owners = vec![2];
        assert!(item.validate().is_err());
        let region = &mut item.samples[0].regions[1];
        region.owners = vec![1];
        region.seed = Some([1.0, 1.0]);
        assert_eq!(
            item.validate(),
            Ok(()),
            "a seed region carries its derived polygon"
        );
        item.samples[0].regions[1].polygon.clear();
        assert_eq!(item.validate(), Ok(()), "an older seed region has none");
        item.samples[0].regions[1].seed = None;
        assert!(item.validate().is_err(), "neither polygon nor seed");
        item.samples[0].boundary.truncate(2);
        assert!(item.validate().is_err(), "a sample needs a boundary");
    }

    #[test]
    fn a_shorter_text_drops_regions_of_removed_letters() {
        let mut sample = sample("ab");
        sample.regions = vec![square(0.0, 0), square(50.0, 1)];
        sample.text = "a".into();
        assert_eq!(sample.retain_valid_owners(), 1);
    }

    #[test]
    fn the_plist_encoding_round_trips_and_reads_version_one_as_empty() {
        let mut first = sample("بسم");
        first.regions = vec![
            square(0.0, 0),
            NeuralRegion {
                owners: vec![0, 1],
                polygon: Vec::new(),
                seed: Some([12.5, -40.0]),
            },
        ];
        let item = NeuralItem {
            samples: vec![first, sample("بب")],
            ..NeuralItem::default()
        };
        let value = plist::to_value(&item).unwrap();
        assert_eq!(NeuralItem::from_value(&value), Ok(item));

        let mut legacy = plist::Dictionary::new();
        legacy.insert("version".into(), 1.into());
        legacy.insert("text".into(), "بسم".into());
        legacy.insert("regions".into(), plist::Value::Array(Vec::new()));
        assert_eq!(
            NeuralItem::from_value(&plist::Value::Dictionary(legacy)),
            Ok(NeuralItem::default())
        );
    }

    #[test]
    fn a_sample_takes_the_contours_mostly_inside_its_boundary() {
        use kurbo::Shape as _;
        let inside = kurbo::Rect::new(0.0, 0.0, 100.0, 100.0).to_path(0.1);
        let across = kurbo::Rect::new(300.0, 0.0, 600.0, 100.0).to_path(0.1);
        let outside = kurbo::Rect::new(700.0, 0.0, 800.0, 100.0).to_path(0.1);
        let contours = vec![inside, across, outside];
        let taken: Vec<usize> = sample("a").contours_in(&contours).map(|(i, _)| i).collect();
        assert_eq!(
            taken,
            vec![0],
            "a contour half outside its boundary is not taken"
        );
    }

    #[test]
    fn a_source_loads_its_canvases_with_their_samples_and_contours() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("font.nufo");
        let mut font = norad::Font::new();
        font.font_info.units_per_em =
            Some(norad::fontinfo::NonNegativeIntegerOrFloat::new(2048.0).unwrap());
        let point =
            |x, y| norad::ContourPoint::new(x, y, norad::PointType::Line, false, None, None);
        let mut glyph = norad::Glyph::new("ba-basic");
        glyph.contours.push(norad::Contour::new(
            vec![
                point(0.0, 0.0),
                point(300.0, 0.0),
                point(300.0, 100.0),
                point(0.0, 100.0),
            ],
            None,
        ));
        let item = NeuralItem {
            samples: vec![sample("بسم")],
            ..NeuralItem::default()
        };
        glyph
            .lib
            .insert(NEURAL_ITEM_KEY.into(), plist::to_value(&item).unwrap());
        font.default_layer_mut().insert_glyph(glyph);
        font.default_layer_mut()
            .insert_glyph(norad::Glyph::new("empty"));
        font.save(&path).unwrap();

        let source = Source::load(&path).unwrap();
        assert_eq!(source.units_per_em, 2048.0);
        assert_eq!(source.canvases.len(), 2);
        let canvas = &source.canvases[0];
        assert_eq!(canvas.name, "ba-basic");
        assert_eq!(canvas.item, item);
        assert_eq!(canvas.contours.len(), 1);
        use kurbo::Shape as _;
        assert_eq!(
            canvas.contours[0].bounding_box(),
            kurbo::Rect::new(0.0, 0.0, 300.0, 100.0)
        );
        assert!(source.canvases[1].item.is_empty());
    }
}
