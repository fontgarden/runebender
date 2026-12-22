// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! In-memory OpenType compilation of the live variable document.
//!
//! Preview and export share Babelfont's fontc source. No saved UFO, subprocess,
//! Python environment or repository build script participates in this pipeline.

#[cfg(test)]
mod arabic_fixture_tests;
pub(super) mod cross_axis;
mod hoi_export;
mod metadata;
mod preview_tolerance;
mod source;
pub(crate) mod stat;
mod varc;
mod vertical;
pub use hoi_export::{HoiBakeOptions, HoiBakeReport, StaticExportSource};
pub(crate) use metadata::glyph_category_from_values;
pub use preview_tolerance::{PreviewChange, PreviewException};
pub mod proof;
#[cfg(not(target_arch = "wasm32"))]
pub mod proof_jobs;

use std::path::PathBuf;
use std::sync::Arc;

use babelfont::convertors::fontir::CompilationOptions;
use fontdrasil::coords::{DesignCoord, DesignLocation};

use super::project::Project;
use super::variable::{LayerId, SourceId};

/// Preserve the Glyphs master's explicit request for fontc to flatten nested components.
pub(crate) const FLATTEN_COMPONENTS_KEY: &str = "com.runebender.glyphs.flattenComponents";

type CompileResult = Result<Arc<CompiledFont>, CompileError>;

/// The revision and the designspace structure a compiled font was made from.
type CompileKey = (
    u64,
    Option<super::model::designspace::CanonicalCompilerStructure>,
);

#[derive(Debug, Default)]
pub(super) struct CompileCache {
    key: Option<CompileKey>,
    result: Option<CompileResult>,
    /// What the snapshot of `result` changed so that it compiles; see
    /// [`Project::preview_exceptions`].
    exceptions: Arc<[PreviewException]>,
    pending: Option<PreviewJob>,
    /// Set while a pointer gesture is in progress; see [`Project::preview_hold`].
    hold: Arc<std::sync::atomic::AtomicBool>,
    /// When the sources last changed while a preview was wanted; the snapshot and compile
    /// wait until the edits pause.
    wanted: Option<web_time::Instant>,
    #[cfg(not(target_arch = "wasm32"))]
    notifications: Option<PreviewNotifications>,
    #[cfg(target_arch = "wasm32")]
    worker: Option<fn(Vec<u8>, PreviewJob)>,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
struct PreviewNotifications(Arc<dyn Fn(Option<std::time::Duration>) + Send + Sync>);

#[cfg(not(target_arch = "wasm32"))]
impl std::fmt::Debug for PreviewNotifications {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreviewNotifications")
            .finish_non_exhaustive()
    }
}

/// How long the sources have to stay unchanged before a preview compile starts.
///
/// A drag ends with a commit, and the next one often follows within a second. Compiling
/// after every commit would take the snapshot on the UI thread each time and keep a compiler
/// thread busy while the next drag wants the frame budget.
const PREVIEW_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);

struct CompileSourceInput {
    id: SourceId,
    name: String,
    location: DesignLocation,
    path: PathBuf,
    default_layer: LayerId,
    is_default: bool,
}

fn canonical_design_location(
    axes: &[super::model::designspace::CanonicalAxis],
    location: &super::model::designspace::CanonicalLocation,
) -> Result<DesignLocation, String> {
    axes.iter()
        .map(|axis| {
            let tag = babelfont::Tag::new(
                axis.coordinates
                    .tag
                    .as_bytes()
                    .try_into()
                    .map_err(|_| "invalid axis tag")?,
            );
            Ok((tag, DesignCoord::new(location.design(axis))))
        })
        .collect()
}

/// One background compilation and its eventual result.
#[derive(Clone, Debug)]
pub struct PreviewJob {
    finished: Arc<std::sync::Mutex<Option<PreviewResult>>>,
    #[cfg(target_arch = "wasm32")]
    exceptions: Arc<[PreviewException]>,
}

type PreviewResult = (CompileResult, Arc<[PreviewException]>);

impl PreviewJob {
    /// Whether this worker has posted its result, including compile errors.
    pub fn is_finished(&self) -> bool {
        self.finished
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some()
    }

    /// Complete this particular job with the font or error returned by its worker.
    #[cfg(target_arch = "wasm32")]
    pub fn finish_worker(&self, result: Result<Arc<CompiledFont>, CompileError>) {
        *self
            .finished
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some((result, self.exceptions.clone()));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn start(project: Project, notifications: Option<PreviewNotifications>) -> Self {
        let job = Self {
            finished: Arc::new(std::sync::Mutex::new(None)),
        };
        let output = job.finished.clone();
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                match project.preview_snapshot() {
                    Ok((font, exceptions)) => {
                        (CompiledFont::build(font).map(Arc::new), exceptions.into())
                    }
                    Err(error) => (Err(error), Arc::from([])),
                }
            }))
            .unwrap_or_else(|_| (Err(CompileError::WorkerStopped), Arc::from([])));
            *output.lock().unwrap_or_else(|error| error.into_inner()) = Some(result);
            if let Some(notifications) = notifications {
                (notifications.0)(None);
            }
        });
        job
    }
}

fn normalized_coords(normalized: &[f64]) -> Vec<skrifa::instance::NormalizedCoord> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "OpenType coordinates use 14 fractional bits"
    )]
    normalized
        .iter()
        .map(|value| skrifa::instance::NormalizedCoord::from_f32(*value as f32))
        .collect()
}

/// Draw the glyph with this index, unhinted and in font units; a glyph without an outline
/// gives an empty path.
fn draw_glyph(
    outlines: &skrifa::outline::OutlineGlyphCollection<'_>,
    id: u32,
    coords: &[skrifa::instance::NormalizedCoord],
) -> Result<kurbo::BezPath, CompileError> {
    use skrifa::{
        instance::{LocationRef, Size},
        outline::{DrawSettings, OutlinePen},
    };
    #[derive(Default)]
    struct Pen(kurbo::BezPath);
    impl OutlinePen for Pen {
        fn move_to(&mut self, x: f32, y: f32) {
            self.0.move_to((f64::from(x), f64::from(y)));
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.0.line_to((f64::from(x), f64::from(y)));
        }
        fn quad_to(&mut self, x: f32, y: f32, x1: f32, y1: f32) {
            self.0
                .quad_to((f64::from(x), f64::from(y)), (f64::from(x1), f64::from(y1)));
        }
        fn curve_to(&mut self, x: f32, y: f32, x1: f32, y1: f32, x2: f32, y2: f32) {
            self.0.curve_to(
                (f64::from(x), f64::from(y)),
                (f64::from(x1), f64::from(y1)),
                (f64::from(x2), f64::from(y2)),
            );
        }
        fn close(&mut self) {
            self.0.close_path();
        }
    }
    let mut pen = Pen::default();
    if let Some(glyph) = outlines.get(skrifa::GlyphId::new(id)) {
        glyph
            .draw(
                DrawSettings::unhinted(Size::unscaled(), LocationRef::new(coords)),
                &mut pen,
            )
            .map_err(|error| CompileError::InvalidBinary(error.to_string()))?;
    }
    Ok(pen.0)
}

/// One diagnostic in the flattened feature source supplied to the compiler.
#[derive(Clone, Debug, serde::Serialize)]
pub struct FeatureDiagnostic {
    /// Byte range in that feature source.
    pub span: std::ops::Range<usize>,
    /// Whether this message is an error.
    pub is_error: bool,
    /// Description supplied by fea-rs.
    pub message: String,
}

/// A production compilation failure with its full human-readable report.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum CompileError {
    /// The project snapshot could not be projected into compiler input.
    Input(String),
    /// The OpenType feature compiler rejected the source.
    Features {
        /// Full compiler report including feature-source lines.
        message: String,
        /// Individual diagnostics in flattened-source order.
        diagnostics: Vec<FeatureDiagnostic>,
    },
    /// The font compiler could not produce a binary.
    Backend(String),
    /// The compiled OpenType binary could not be read.
    InvalidBinary(String),
    /// A compiler worker terminated unexpectedly.
    WorkerStopped,
}

impl CompileError {
    /// Full human-readable context for this failure.
    pub fn message(&self) -> &str {
        match self {
            Self::Input(message)
            | Self::Features { message, .. }
            | Self::Backend(message)
            | Self::InvalidBinary(message) => message,
            Self::WorkerStopped => {
                "The font compiler stopped unexpectedly; check source compatibility"
            }
        }
    }

    /// Structured source diagnostics, when the feature compiler supplied them.
    pub fn diagnostics(&self) -> &[FeatureDiagnostic] {
        match self {
            Self::Features { diagnostics, .. } => diagnostics,
            _ => &[],
        }
    }
}

impl serde::Serialize for CompileError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct as _;
        let mut output = serializer.serialize_struct("CompileError", 2)?;
        output.serialize_field("message", self.message())?;
        output.serialize_field("diagnostics", self.diagnostics())?;
        output.end()
    }
}

impl std::fmt::Display for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for CompileError {}

impl From<String> for CompileError {
    fn from(message: String) -> Self {
        Self::Input(message)
    }
}

impl From<CompileError> for String {
    fn from(error: CompileError) -> Self {
        error.to_string()
    }
}

impl From<fontc::Error> for CompileError {
    fn from(error: fontc::Error) -> Self {
        if let fontc::Error::Backend(fontbe::error::Error::FeaCompileError(fea)) = error {
            let diagnostics = fea
                .diagnostics()
                .into_iter()
                .flat_map(|set| set.diagnostics())
                .map(|diagnostic| FeatureDiagnostic {
                    span: diagnostic.span(),
                    is_error: diagnostic.is_error(),
                    message: diagnostic.text().to_owned(),
                })
                .collect();
            Self::Features {
                message: fea.display_verbose().to_string(),
                diagnostics,
            }
        } else {
            Self::Backend(error.to_string())
        }
    }
}

/// Editor compilation keeps source glyph names for selection, shaping and proof overlays.
#[derive(Clone, Copy, Debug, Default)]
pub struct PreviewCompileOptions;

/// Production OpenType options shared by native, browser and headless exports.
#[derive(Clone, Copy, Debug)]
pub struct ExportCompileOptions {
    /// Use production names in the OpenType post table.
    pub production_names: bool,
    /// Emit a VARC table for supported variable components.
    pub produce_varc_table: bool,
}

impl Default for ExportCompileOptions {
    fn default() -> Self {
        Self {
            production_names: true,
            produce_varc_table: false,
        }
    }
}

impl From<PreviewCompileOptions> for CompilationOptions {
    fn from(_: PreviewCompileOptions) -> Self {
        Self {
            dont_use_production_names: true,
            produce_varc_table: false,
            ..Self::default()
        }
    }
}

impl From<ExportCompileOptions> for CompilationOptions {
    fn from(options: ExportCompileOptions) -> Self {
        Self {
            dont_use_production_names: !options.production_names,
            produce_varc_table: options.produce_varc_table,
            ..Self::default()
        }
    }
}

/// A compiled, immutable revision, shared by shaping and binary export.
#[derive(Clone, Debug, PartialEq)]
pub struct CompiledFont {
    /// Complete OpenType font, including variable outlines and positioning.
    pub bytes: Arc<Vec<u8>>,
    /// Glyph names in the compiler's final glyph order.
    pub glyph_order: Vec<String>,
    /// Axis tags in the compiled font's coordinate order.
    pub axis_tags: Vec<String>,
    /// Each glyph's index in `glyph_order`, for drawing one glyph by name.
    pub glyph_ids: std::collections::HashMap<String, u32>,
}

impl CompiledFont {
    /// Compiled advances, including HVAR, for encoded and unencoded glyphs.
    pub fn advances(&self, normalized: &[f64]) -> Result<Vec<(String, f64)>, CompileError> {
        use skrifa::{
            MetadataProvider as _,
            instance::{LocationRef, Size},
        };
        let font = skrifa::FontRef::new(&self.bytes)
            .map_err(|error| CompileError::InvalidBinary(error.to_string()))?;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "OpenType coordinates use 14 fractional bits"
        )]
        let coords: Vec<_> = normalized
            .iter()
            .map(|value| skrifa::instance::NormalizedCoord::from_f32(*value as f32))
            .collect();
        let metrics = font.glyph_metrics(Size::unscaled(), LocationRef::new(&coords));
        self.glyph_order
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let id = skrifa::GlyphId::new(
                    u32::try_from(index)
                        .map_err(|_| CompileError::InvalidBinary("glyph id overflow".into()))?,
                );
                Ok((
                    name.clone(),
                    f64::from(metrics.advance_width(id).unwrap_or(0.0)),
                ))
            })
            .collect()
    }

    /// Draw one glyph's compiled outline at a normalized location.
    ///
    /// `Ok(None)` when the font has no glyph of that name.
    /// Text draws only the glyphs it shows, so this avoids drawing the whole font after
    /// every compile; use [`Self::outlines`] when every glyph is wanted.
    pub fn outline(
        &self,
        name: &str,
        normalized: &[f64],
    ) -> Result<Option<kurbo::BezPath>, CompileError> {
        let Some(&id) = self.glyph_ids.get(name) else {
            return Ok(None);
        };
        // Reading the table directory again for each glyph is small beside drawing it.
        let font = skrifa::FontRef::new(&self.bytes)
            .map_err(|error| CompileError::InvalidBinary(error.to_string()))?;
        use skrifa::MetadataProvider as _;
        let coords = normalized_coords(normalized);
        draw_glyph(&font.outline_glyphs(), id, &coords).map(Some)
    }

    /// Draw the compiled outlines at the same normalized location as shaping.
    pub fn outlines(
        &self,
        normalized: &[f64],
    ) -> Result<Vec<(String, Arc<kurbo::BezPath>)>, CompileError> {
        use skrifa::MetadataProvider as _;
        let font = skrifa::FontRef::new(&self.bytes)
            .map_err(|error| CompileError::InvalidBinary(error.to_string()))?;
        let coords = normalized_coords(normalized);
        let outlines = font.outline_glyphs();
        self.glyph_order
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let id = u32::try_from(index)
                    .map_err(|_| CompileError::InvalidBinary("glyph id overflow".into()))?;
                Ok((name.clone(), Arc::new(draw_glyph(&outlines, id, &coords)?)))
            })
            .collect()
    }

    /// Wrap this OpenType font in WOFF2 using single-threaded Brotli compression.
    #[cfg(feature = "woff2")]
    pub fn woff2_bytes(&self) -> Result<Vec<u8>, CompileError> {
        // Null table transforms retain the compiler's glyf/loca representation.
        ttf2woff2::encode_no_transform(&self.bytes, ttf2woff2::BrotliQuality::default())
            .map_err(|error| CompileError::Backend(format!("WOFF2 encoding: {error}")))
    }

    /// Compile an editor snapshot with its original source glyph names.
    /// `head.modified` uses the captured creation time, not the export wall clock.
    pub fn build(font: babelfont::Font) -> Result<Self, CompileError> {
        Self::build_with_options(font, PreviewCompileOptions.into())
    }

    /// Compile an export snapshot with production naming and variable component options.
    pub fn export(
        font: babelfont::Font,
        options: ExportCompileOptions,
    ) -> Result<Self, CompileError> {
        Self::build_with_options(font, options.into())
    }

    fn build_with_options(
        font: babelfont::Font,
        options: CompilationOptions,
    ) -> Result<Self, CompileError> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                Self::build_inner(font, options)
            }))
            .map_err(|_| CompileError::WorkerStopped)?
        }
        #[cfg(target_arch = "wasm32")]
        Self::build_inner(font, options)
    }

    fn build_inner(
        mut font: babelfont::Font,
        options: CompilationOptions,
    ) -> Result<Self, CompileError> {
        let _compile = tracing::info_span!(
            "compile_font",
            glyphs = font.glyphs.len(),
            masters = font.masters.len()
        )
        .entered();
        if font.masters.is_empty() || font.glyphs.iter().next().is_none() {
            return Err("the font needs a source and at least one glyph"
                .to_string()
                .into());
        }
        // This snapshot already represents UFO semantics. The convenience compiler
        // applies Glyphs feature rewrites whose AST cannot parse fractional rule
        // conditions. Preserve raw FEA and pass the Babelfont IR source to fontc.
        use babelfont::filters::{FontFilter as _, RetainGlyphs, RewriteSmartAxes};
        let smart_components = font
            .glyphs
            .iter()
            .any(|glyph| glyph.layers.iter().any(|layer| layer.is_smart_composite()));
        let variable_components = options.produce_varc_table
            && (smart_components || font.glyphs.iter().any(varc::has_changing_membership));
        if variable_components {
            varc::validate_internal_axes(&font)?;
            RewriteSmartAxes
                .apply(&mut font)
                .map_err(|error| error.to_string())?;
        } else if smart_components {
            varc::flatten_components(&mut font)?;
        }
        source::expand_live_strokes(&mut font)?;
        source::decompose_corner_components(&mut font)?;
        let features = std::mem::take(&mut font.features);
        let names = font
            .glyphs
            .iter()
            .filter(|g| g.exported)
            .map(|g| g.name.to_string())
            .collect();
        RetainGlyphs::new(names)
            .apply(&mut font)
            .map_err(|error| error.to_string())?;
        font.features = features;
        // The project already captured its include graph.
        // Disable fontc filesystem resolution even for snapshots supplied by other callers.
        font.source = None;
        font.features.include_paths.clear();
        let cross_axis = cross_axis::CrossAxisResolver::take_from_snapshot(&mut font)?;
        let varc = variable_components
            .then(|| varc::Plan::take(&mut font))
            .transpose()?;
        let static_rules = font.format_specific.contains_key(source::STATIC_RULES_KEY);
        let mut compiler_options = fontc::Options::default();
        if font.format_specific.remove(FLATTEN_COMPONENTS_KEY)
            == Some(serde_json::Value::Bool(true))
        {
            compiler_options
                .flags
                .insert(fontc::Flags::FLATTEN_COMPONENTS);
        }
        let mut source = source::CompilerSource::from_snapshot(font, options)?;
        let varc = varc.map(|plan| (plan, source.capture_glyph_order()));
        let bytes = fontc::generate_font(Box::new(source), compiler_options)?;
        let bytes = if static_rules {
            source::materialize_static_rules(&bytes)?
        } else {
            bytes
        };
        let bytes = match varc {
            Some((plan, output)) => {
                let order = output
                    .try_recv()
                    .ok()
                    .and_then(|output| output.try_get())
                    .ok_or_else(|| {
                        "fontc did not produce a final glyph order for VARC".to_owned()
                    })?;
                plan.finish(bytes, &order)?
            }
            None => bytes,
        };
        let bytes = match cross_axis {
            Some(resolver) => resolver.patch_avar2(bytes)?,
            None => bytes,
        };
        Self::from_bytes(stable_modified_timestamp(bytes)?)
    }

    /// Index the glyphs and variation axes of a compiled OpenType font for proofing.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, CompileError> {
        use skrifa::MetadataProvider as _;
        let font = skrifa::FontRef::new(&bytes)
            .map_err(|error| CompileError::InvalidBinary(error.to_string()))?;
        let axis_tags = font
            .axes()
            .iter()
            .map(|axis| axis.tag().to_string())
            .collect();
        let glyph_order = compiled_glyph_order(&font).map_err(CompileError::InvalidBinary)?;
        let glyph_ids = glyph_order
            .iter()
            .enumerate()
            .filter_map(|(index, name)| Some((name.clone(), u32::try_from(index).ok()?)))
            .collect();
        Ok(Self {
            bytes: Arc::new(bytes),
            glyph_order,
            axis_tags,
            glyph_ids,
        })
    }
}

/// Read the glyph names in a single pass through the compiled font's `post` table.
pub(crate) fn compiled_glyph_order(font: &skrifa::FontRef<'_>) -> Result<Vec<String>, String> {
    use skrifa::{MetadataProvider as _, raw::TableProvider as _};
    let count = font.maxp().map_err(|error| error.to_string())?.num_glyphs();
    let mut found = vec![None; usize::from(count)];
    for (id, name) in font.glyph_names().iter() {
        if let Some(slot) = usize::try_from(id.to_u32())
            .ok()
            .and_then(|index| found.get_mut(index))
        {
            *slot = Some(name.to_string());
        }
    }
    found
        .into_iter()
        .enumerate()
        .map(|(id, name)| name.ok_or_else(|| format!("compiled font has no name for glyph {id}")))
        .collect()
}

#[cfg(test)]
#[test]
fn the_layout_revision_ignores_point_moves_and_outline_compatibility() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/core/Core.designspace");
    let mut project = Project::load(&path).unwrap();
    let mut sources = project.document_sources();
    let regular = sources.next().unwrap().default_layer();
    let bold = sources.next().unwrap().default_layer();
    drop(sources);
    let glyph = project
        .glyph_names()
        .find(|name| {
            project
                .document_layer(name, &regular)
                .is_some_and(|layer| layer.contours().next().is_some())
        })
        .expect("a glyph with contours")
        .to_string();
    let layout = project.layout_revision();
    let revision = project.document_revision();

    // A point move is a new document revision, but not a new layout.
    let point = project
        .document_layer(&glyph, &regular)
        .unwrap()
        .contours()
        .next()
        .unwrap()
        .points()
        .next()
        .unwrap();
    let (id, at) = (point.id(), point.position());
    project
        .edit_document_layer(&glyph, &regular, |draft| {
            draft.set_point_position(id, at + kurbo::Vec2::new(8.0, 0.0))?;
            Ok(())
        })
        .unwrap();
    assert_ne!(project.document_revision(), revision);
    assert_eq!(project.layout_revision(), layout);

    // Contours that no longer interpolate stop the complete font, not the layout.
    project
        .edit_document_layer(&glyph, &bold, |draft| {
            draft.clear_contours();
            Ok(())
        })
        .unwrap();
    assert!(project.compile().is_err());
    assert_eq!(project.layout_revision(), layout);

    // A width edit changes layout.
    project
        .edit_document_layer(&glyph, &regular, |draft| {
            draft.set_width(777.0)?;
            Ok(())
        })
        .unwrap();
    assert_ne!(project.layout_revision(), layout);
}

/// Keep a compiled snapshot independent of the second when fontc finishes.
///
/// fontbe stamps `head.modified` with the wall clock. The creation time comes from the captured
/// Babelfont source and remains unchanged; using it for `modified` makes preview and export bytes
/// reproducible for the same snapshot. Repair both OpenType checksums after changing the header.
fn stable_modified_timestamp(mut bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    let (head_offset, head_length, record_index) = {
        let font = skrifa::raw::FontRef::new(&bytes).map_err(|error| error.to_string())?;
        let (index, record) = font
            .table_directory()
            .table_records()
            .iter()
            .enumerate()
            .find(|(_, record)| record.tag() == write_fonts::types::Tag::new(b"head"))
            .ok_or("compiled font has no head table")?;
        (
            usize::try_from(record.offset()).map_err(|_| "head offset exceeds platform size")?,
            usize::try_from(record.length()).map_err(|_| "head length exceeds platform size")?,
            index,
        )
    };
    let head_end = head_offset
        .checked_add(head_length)
        .ok_or("compiled head table exceeds font data")?;
    if head_length < 36 || bytes.get(head_offset..head_end).is_none() {
        return Err("compiled font has a truncated head table".into());
    }
    let record_checksum_offset = 12_usize
        .checked_add(
            record_index
                .checked_mul(16)
                .ok_or("compiled table directory is too large")?,
        )
        .and_then(|offset| offset.checked_add(4))
        .ok_or("compiled table directory is too large")?;
    if bytes
        .get(record_checksum_offset..record_checksum_offset + 4)
        .is_none()
    {
        return Err("compiled font has a truncated table directory".into());
    }

    let created: [u8; 8] = bytes[head_offset + 20..head_offset + 28]
        .try_into()
        .expect("validated head table contains creation time");
    if bytes[head_offset + 28..head_offset + 36] == created {
        return Ok(bytes);
    }
    bytes[head_offset + 28..head_offset + 36].copy_from_slice(&created);
    bytes[head_offset + 8..head_offset + 12].fill(0);
    let head_checksum = skrifa::raw::tables::compute_checksum(&bytes[head_offset..head_end]);
    bytes[record_checksum_offset..record_checksum_offset + 4]
        .copy_from_slice(&head_checksum.to_be_bytes());
    let font_checksum = skrifa::raw::tables::compute_checksum(&bytes);
    let adjustment = 0xB1B0_AFBA_u32.wrapping_sub(font_checksum);
    bytes[head_offset + 8..head_offset + 12].copy_from_slice(&adjustment.to_be_bytes());
    Ok(bytes)
}

impl Project {
    /// A Babelfont snapshot of all live source layers, including unsaved edits.
    /// UFO-only metadata remains in the document's persistence adapter.
    pub fn babelfont_snapshot(&self) -> Result<babelfont::Font, CompileError> {
        self.snapshot_with_features(None)
            .map_err(CompileError::Input)
    }

    /// Build an unbaked, editable [`babelfont::Font`] document for direct `.babelfont` JSON save.
    pub fn export_babelfont(&self) -> Result<babelfont::Font, String> {
        let mut font = self.source_snapshot_with_features(None, true)?;
        font.format_specific.remove(stat::STAT_PLAN_KEY);
        font.format_specific.remove(FLATTEN_COMPONENTS_KEY);
        Ok(font)
    }

    /// Check a feature draft with all live masters, axes and Designspace rules.
    /// This does not apply the draft or change the cached preview revision.
    pub fn check_features(&self, features: &str) -> Result<(), CompileError> {
        CompiledFont::build(self.snapshot_with_features(Some(features))?).map(|_| ())
    }

    fn snapshot_with_features(
        &self,
        feature_text: Option<&str>,
    ) -> Result<babelfont::Font, String> {
        let mut font = self.source_snapshot_with_features(feature_text, true)?;
        self.propagate_component_anchors(&mut font);
        self.bake_hoi_snapshot(&mut font, HoiBakeOptions::default())?;
        source::expand_live_strokes(&mut font)?;
        source::decompose_corner_components(&mut font)?;
        Ok(font)
    }

    /// Give each composite without anchors the anchors of its components.
    ///
    /// fontc reads only the anchors a glyph has itself for UFO sources, so a letter built from
    /// a base and a dot would take no marks in the compiled font.
    /// The editor and the text line use [`effective_document_anchors`]; the compiled font
    /// gets the same anchors here, so both attach marks in the same way.
    ///
    /// [`effective_document_anchors`]: super::composites::effective_document_anchors
    fn propagate_component_anchors(&self, font: &mut babelfont::Font) {
        let layers = self
            .document_sources()
            .map(|source| source.default_layer())
            .chain(self.document_designspace().into_iter().flat_map(|ds| {
                ds.sparse_sources()
                    .iter()
                    .map(|source| source.layer.clone())
            }));
        for layer_id in layers {
            let key = super::babelfont::layer_key(&layer_id);
            for glyph in &mut font.glyphs.0 {
                let Some(view) = self.document_layer(&glyph.name, &layer_id) else {
                    continue;
                };
                if view.anchors().next().is_some() || view.components().next().is_none() {
                    continue;
                }
                let anchors = self.layer_component_anchors(view, &layer_id);
                if let Some(layer) = glyph.get_layer_mut(&key) {
                    layer.anchors = anchors
                        .into_iter()
                        .map(|(name, point)| babelfont::Anchor {
                            x: point.x,
                            y: point.y,
                            name,
                            ..babelfont::Anchor::default()
                        })
                        .collect();
                }
            }
        }
    }

    fn source_snapshot_with_features(
        &self,
        feature_text: Option<&str>,
        variable_rules: bool,
    ) -> Result<babelfont::Font, String> {
        let mut font = self.variable_font();
        let structure = self.compiler_structure();
        let axes = structure
            .as_ref()
            .map(|structure| structure.axes.as_slice())
            .unwrap_or_default();
        font.axes = axes
            .iter()
            .map(|axis| {
                let mut backend = axis.coordinates.backend()?;
                backend.hidden = axis.hidden;
                for label in &axis.labels {
                    backend
                        .name
                        .insert(label.language.clone(), label.value.clone());
                }
                Ok::<_, String>(backend)
            })
            .collect::<Result<_, _>>()?;
        let compile_sources = if let Some(structure) = &structure {
            structure
                .sources
                .iter()
                .map(|source| {
                    let normalized = source.location.to_normalized(&structure.axes)?;
                    let resolved_path = self
                        .document_source_path(source.id())
                        .ok_or("canonical source identity is not loaded")?
                        .to_path_buf();
                    Ok(CompileSourceInput {
                        id: source.id(),
                        name: source.display_name().to_owned(),
                        location: canonical_design_location(&structure.axes, &source.location)?,
                        path: resolved_path,
                        default_layer: source.default_layer.clone(),
                        is_default: normalized.values().all(|value| value.abs() < 1e-9),
                    })
                })
                .collect::<Result<Vec<_>, String>>()?
        } else {
            let default = self.default_source_index();
            self.document_sources()
                .enumerate()
                .map(|(index, source)| {
                    Ok(CompileSourceInput {
                        id: source.id(),
                        name: source.name().to_owned(),
                        location: DesignLocation::default(),
                        path: source.path().to_path_buf(),
                        default_layer: source.default_layer(),
                        is_default: index == default,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?
        };
        let default_source = compile_sources
            .iter()
            .find(|source| source.is_default)
            .ok_or("designspace has no default source")?;
        let default_id = default_source.id;
        let info = self
            .document_font_info(default_id)
            .expect("default source retains canonical font info");
        font.upm = metadata::units_per_em(info.metrics.units_per_em.unwrap_or(1000.0))?;
        font.names.family_name = info
            .names
            .family_name
            .as_deref()
            .unwrap_or("Untitled")
            .into();
        font.names.preferred_subfamily_name =
            info.names.style_name.as_deref().unwrap_or("Regular").into();
        let features = feature_text
            .unwrap_or(
                self.document_feature_text(default_id)
                    .expect("default source metadata"),
            )
            .lines()
            .filter(|line| line.trim() != crate::font::feature_includes::GENERATED_INCLUDE_LINE)
            .collect::<Vec<_>>()
            .join("\n");
        let captured = self.capture_features(&default_source.path, &features)?;
        font.features = babelfont::Features::from_fea(&captured.text);
        metadata::apply(&mut font, info)?;
        if variable_rules {
            metadata::rules(structure.as_ref(), &mut font)?;
            if let Some(structure) = structure.as_ref() {
                cross_axis::CrossAxisResolver::attach_to_snapshot(structure, &mut font)?;
            }
            if let Some(plan) = structure.as_ref().and_then(stat::derive_from_structure) {
                font.format_specific.insert(
                    stat::STAT_PLAN_KEY.into(),
                    serde_json::to_value(plan).map_err(|error| error.to_string())?,
                );
            }
        }
        font.source = None;
        font.masters.clear();
        let default_metadata = self
            .document_font_metadata(default_id)
            .expect("default source metadata");
        metadata::apply_groups(
            &mut font,
            default_metadata
                .groups()
                .iter()
                .map(|(name, members)| (name.clone(), members.clone())),
        );
        for source in &compile_sources {
            let source_id = source.id;
            let mut master = babelfont::Master::new(
                &source.name,
                source_id.0.to_string(),
                source.location.clone(),
            );
            let info = self
                .document_font_info(source_id)
                .expect("source identity retains canonical font info");
            metadata::metrics(&mut master, info)?;
            for (key, value) in [
                (babelfont::MetricType::Ascender, info.metrics.ascender),
                (babelfont::MetricType::Descender, info.metrics.descender),
                (babelfont::MetricType::XHeight, info.metrics.x_height),
                (babelfont::MetricType::CapHeight, info.metrics.cap_height),
                (
                    babelfont::MetricType::ItalicAngle,
                    info.metrics.italic_angle,
                ),
            ] {
                if let Some(value) = value {
                    let name = format!("{key:?}");
                    master.metrics.insert(key, metadata::metric(&name, value)?);
                }
            }
            metadata::apply_kerning(
                &mut master,
                self.document_font_metadata(source_id)
                    .expect("source metadata")
                    .kerning_pairs()
                    .map(|(left, right, value)| {
                        (
                            left.as_raw_name().to_owned(),
                            right.as_raw_name().to_owned(),
                            value,
                        )
                    }),
            )?;
            font.masters.push(master);
        }
        // Source identities, compiler layer keys, and sparse locations are shared by every glyph.
        let mut source_layers = compile_sources
            .iter()
            .take(if structure.is_some() {
                compile_sources.len()
            } else {
                1
            })
            .map(|source| {
                let layer = &source.default_layer;
                (layer, super::babelfont::layer_key(layer), None)
            })
            .collect::<Vec<_>>();
        if let Some(structure) = &structure {
            for source in &structure.sparse_sources {
                source_layers.push((
                    &source.layer,
                    super::babelfont::layer_key(&source.layer),
                    Some(canonical_design_location(
                        &structure.axes,
                        &source.location,
                    )?),
                ));
            }
        }
        let format = self.variable.source_formats.get(&default_id);
        if format.is_some_and(|source| source.flatten_components()) {
            font.format_specific
                .insert(FLATTEN_COMPONENTS_KEY.into(), serde_json::Value::Bool(true));
        }
        let glyph_data = format
            .filter(|source| source.has_glyphs_metadata_projection())
            .map(|_| glyphs_reader::glyphdata::GlyphData::default());
        let mut corner_components: std::collections::BTreeMap<
            String,
            std::collections::BTreeMap<
                String,
                Vec<super::model::corner_components::CornerComponent>,
            >,
        > = std::collections::BTreeMap::new();
        let mut contour_strokes: std::collections::BTreeMap<
            String,
            std::collections::BTreeMap<String, Vec<super::model::contour_strokes::ContourStroke>>,
        > = std::collections::BTreeMap::new();
        let default_stroke = self.document_default_stroke();
        for glyph in &mut font.glyphs.0 {
            if let Some(name) = format.and_then(|source| source.production_name(&glyph.name)) {
                glyph.production_name = Some(name.into());
            }
            let source_glyph_metadata =
                self.document_source_glyph_metadata(default_id, &glyph.name);
            let records = self
                .variable
                .glyphs
                .get(glyph.name.as_str())
                .ok_or_else(|| format!("unknown glyph {}", glyph.name))?;
            let glyph_name = glyph.name.to_string();
            let mut has_source = false;
            for (id, key, sparse) in &source_layers {
                let Some(preserved) = records.layers.get(id) else {
                    continue;
                };
                has_source = true;
                if let Some(layer) = glyph.get_layer_mut(key) {
                    let view = super::LayerView::new(layer, preserved);
                    let height = view.height();
                    let vertical_origin = view.vertical_origin();
                    let corners = view.corner_components();
                    let strokes = view.contour_strokes();
                    vertical::set_layer_metrics(layer, height, vertical_origin)?;
                    if !corners.is_empty() {
                        corner_components
                            .entry(glyph_name.clone())
                            .or_default()
                            .insert(key.clone(), corners);
                    }
                    if !strokes.is_empty() {
                        contour_strokes
                            .entry(glyph_name.clone())
                            .or_default()
                            .insert(key.clone(), strokes);
                    }
                    if let Some(location) = sparse {
                        layer.location = Some(location.clone());
                    }
                }
            }
            glyph.exported =
                has_source && source_glyph_metadata.is_none_or(|metadata| metadata.exported());
            if let Some(layer) = self.document_layer(&glyph.name, &default_source.default_layer) {
                glyph.codepoints = layer.codepoints().map(u32::from).collect();
                // Glyphs supplies default production names from GlyphData when the source
                // has no override. Keep those inferred names in the compiler snapshot.
                if glyph.production_name.is_none()
                    && let Some(data) = &glyph_data
                {
                    let codepoints = glyph.codepoints.to_vec();
                    glyph.production_name = data
                        .query(&glyph.name, Some(&codepoints))
                        .and_then(|info| info.production_name)
                        .map(Into::into);
                }
                let explicit_category =
                    source_glyph_metadata.and_then(|metadata| metadata.category());
                let inherited = (explicit_category.is_none()
                    && layer.anchors().next().is_none()
                    && layer.components().next().is_some())
                .then(|| self.layer_component_anchors(layer, &default_source.default_layer));
                glyph.category = glyph_category_from_values(
                    &glyph.name,
                    explicit_category,
                    layer.codepoints(),
                    layer
                        .anchors()
                        .map(|anchor| anchor.name())
                        .chain(inherited.iter().flatten().map(|(name, _)| name.as_str())),
                )?;
            }
        }
        source::attach_corner_components(&mut font, &corner_components)?;
        source::attach_contour_strokes(&mut font, &contour_strokes, default_stroke.as_ref())?;
        if self.variable.glyphs.values().any(|glyph| {
            glyph
                .layers
                .values()
                .any(|layer| layer.has_smart_component_data())
        }) {
            varc::project_axes(self, &mut font, &default_source.default_layer)?;
        }
        font.instances = if let Some(structure) = &structure {
            structure
                .instances
                .iter()
                .map(|instance| {
                    Ok(babelfont::Instance {
                        id: format!("instance-{}", instance.id().get()),
                        name: instance.display_name().into(),
                        location: canonical_design_location(&structure.axes, &instance.location)?,
                        ..babelfont::Instance::default()
                    })
                })
                .collect::<Result<_, String>>()?
        } else {
            Vec::new()
        };
        Ok(font)
    }

    /// Compile production TrueType for one member of a builder family.
    ///
    /// The optional family name is applied to this export without editing the source names.
    pub fn compile_family_source(
        &self,
        variable: bool,
        family_name: Option<&str>,
    ) -> Result<CompiledFont, CompileError> {
        self.compile_family_source_with_stat(variable, family_name, None)
    }

    /// Compile production TrueType for one builder-family member, optionally overriding its STAT plan.
    pub(crate) fn compile_family_source_with_stat(
        &self,
        variable: bool,
        family_name: Option<&str>,
        stat_override: Option<&stat::StatPlan>,
    ) -> Result<CompiledFont, CompileError> {
        let mut snapshot = if variable {
            self.babelfont_snapshot()?
        } else {
            self.static_babelfont_snapshot(&super::var_model::Location::new())?
        };
        if let Some(name) = family_name {
            snapshot.format_specific.insert(
                source::CONFIGURED_FAMILY_KEY.into(),
                serde_json::Value::String(name.to_owned()),
            );
            snapshot.names.family_name = name.into();
            snapshot.names.typographic_family = name.into();
            snapshot.names.full_name = babelfont::I18NDictionary::default();
            snapshot.names.postscript_name = babelfont::I18NDictionary::default();
            snapshot.names.unique_id = babelfont::I18NDictionary::default();
        }
        if let Some(plan) = stat_override {
            stat::attach_to_snapshot(plan, &mut snapshot)?;
        }
        CompiledFont::export(snapshot, ExportCompileOptions::default())
    }

    /// Compile the complete unsaved document with the source names used by editor lookups.
    pub fn compile(&self) -> Result<CompiledFont, CompileError> {
        CompiledFont::build(self.babelfont_snapshot()?)
    }

    /// The snapshot of the background preview compile, and what it changed so that it compiles.
    ///
    /// This is [`Self::babelfont_snapshot`] with the contours that do not interpolate removed,
    /// and with each anchor that the default master lacks removed; see the module
    /// `preview_tolerance`. One unfinished glyph then does not take interpolated outlines,
    /// proofs and the axes panel from the whole font. Export uses the complete snapshot and
    /// still reports the precise failure.
    pub fn preview_snapshot(
        &self,
    ) -> Result<(babelfont::Font, Vec<PreviewException>), CompileError> {
        let mut font = self.babelfont_snapshot()?;
        let exceptions = preview_tolerance::make_tolerant(&mut font)?;
        Ok((font, exceptions))
    }

    /// The glyphs that the current compiled preview shows differently from their sources, in
    /// glyph name order.
    ///
    /// The list belongs to the result of [`Self::compiled_preview`] or
    /// [`Self::request_preview`], and it is empty while no preview result is ready.
    pub fn preview_exceptions(&self) -> Arc<[PreviewException]> {
        self.compile_cache().exceptions.clone()
    }

    fn compile_key(&self) -> CompileKey {
        (self.variable.revision, self.compiler_structure())
    }

    fn compile_cache(&self) -> std::sync::MutexGuard<'_, CompileCache> {
        self.variable
            .compiled
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// Reuse a compiled revision for headless callers and deterministic proofs.
    pub fn compiled_preview(&self) -> Result<Arc<CompiledFont>, CompileError> {
        let key = self.compile_key();
        let mut cache = self.compile_cache();
        if cache.key.as_ref() != Some(&key) || cache.result.is_none() {
            let (result, exceptions) = match self.preview_snapshot() {
                Ok((font, exceptions)) => {
                    (CompiledFont::build(font).map(Arc::new), exceptions.into())
                }
                Err(error) => (Err(error), Arc::from([])),
            };
            cache.result = Some(result);
            cache.exceptions = exceptions;
            cache.key = Some(key);
            cache.pending = None;
            cache.wanted = None;
        }
        cache.result.as_ref().expect("compiled revision").clone()
    }

    /// The flag that postpones the snapshot for the preview compile.
    ///
    /// During a pointer gesture the editor retains the previous compiled preview.
    /// [`Self::request_preview`] can start the next job after the flag is cleared.
    pub fn preview_hold(&self) -> Arc<std::sync::atomic::AtomicBool> {
        self.compile_cache().hold.clone()
    }

    /// Install the browser host's asynchronous compiler for this document.
    #[cfg(target_arch = "wasm32")]
    pub fn set_preview_worker(&self, worker: fn(Vec<u8>, PreviewJob)) {
        self.compile_cache().worker = Some(worker);
    }

    /// Install a native host callback for debounce timers and compiler completion.
    ///
    /// The callback receives a delay for a new timer, or `None` for a worker result.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_preview_notifications(
        &self,
        notify: impl Fn(Option<std::time::Duration>) + Send + Sync + 'static,
    ) {
        let mut cache = self.compile_cache();
        // A timer can expire during a gesture. Resume once its release rebuilds the view.
        if cache.pending.is_none()
            && !cache.hold.load(std::sync::atomic::Ordering::Relaxed)
            && cache
                .wanted
                .is_some_and(|since| since.elapsed() >= PREVIEW_DEBOUNCE)
        {
            notify(None);
        }
        cache.notifications = Some(PreviewNotifications(Arc::new(notify)));
    }

    /// Request the latest preview, scheduling compilation on the host's worker.
    /// One compile runs at a time. Edits during a compile wait for it to end, then one
    /// snapshot of the latest sources starts the next compile; stale results never publish.
    pub fn request_preview(&self) -> Result<Option<Arc<CompiledFont>>, CompileError> {
        #[cfg(target_arch = "wasm32")]
        if self.compile_cache().worker.is_none() {
            return self.compiled_preview().map(Some);
        }
        let key = self.compile_key();
        let mut cache = self.compile_cache();
        let hold = cache.hold.load(std::sync::atomic::Ordering::Relaxed);
        if cache.key.as_ref() != Some(&key) {
            cache.result = None;
            cache.exceptions = Arc::from([]);
            cache.key = Some(key);
            cache.wanted = Some(web_time::Instant::now());
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(notifications) = &cache.notifications {
                (notifications.0)(Some(PREVIEW_DEBOUNCE));
            }
        }
        if cache.pending.as_ref().is_some_and(PreviewJob::is_finished) {
            let job = cache.pending.take().expect("finished job");
            let (result, exceptions) = job
                .finished
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take()
                .expect("finished result");
            if cache.wanted.is_none() {
                // A pending debounce means the key changed after this job started,
                // so its result belongs to an older revision.
                cache.result = Some(result);
                cache.exceptions = exceptions;
            }
        }
        // Start one compile at a time and retain the previous display during a gesture.
        if cache.pending.is_none()
            && !hold
            && cache
                .wanted
                .is_some_and(|since| since.elapsed() >= PREVIEW_DEBOUNCE)
        {
            cache.wanted = None;
            #[cfg(not(target_arch = "wasm32"))]
            {
                cache.pending = Some(PreviewJob::start(
                    self.snapshot_for_worker(),
                    cache.notifications.clone(),
                ));
            }
            #[cfg(target_arch = "wasm32")]
            match self.preview_snapshot() {
                Ok((font, exceptions)) => match serde_json::to_vec(&font) {
                    Ok(snapshot) => {
                        let job = PreviewJob {
                            finished: Arc::default(),
                            exceptions: exceptions.into(),
                        };
                        cache.pending = Some(job.clone());
                        let worker = cache.worker.expect("browser worker installed");
                        worker(snapshot, job);
                    }
                    Err(error) => cache.result = Some(Err(CompileError::Input(error.to_string()))),
                },
                Err(error) => cache.result = Some(Err(error)),
            }
        }
        cache.result.clone().transpose()
    }

    /// The current background job, if the UI should arrange a completion wakeup.
    pub fn preview_job(&self) -> Option<PreviewJob> {
        self.compile_cache().pending.clone()
    }

    /// Whether a preview is still on its way: a compile is running, or edits are waiting
    /// for their pause before one starts. Call [`Self::request_preview`] to advance the queue.
    pub fn preview_pending(&self) -> bool {
        let cache = self.compile_cache();
        cache.pending.is_some() || cache.wanted.is_some()
    }
}
