// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Compile and publish production fonts from the live document.

#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[cfg(not(target_arch = "wasm32"))]
use runebender::font::compiler::{CompiledFont, ExportCompileOptions, HoiBakeOptions};
#[cfg(not(target_arch = "wasm32"))]
use runebender::font::project::Project;
#[cfg(not(target_arch = "wasm32"))]
use runebender::workflows::guarded_file;

#[cfg(target_arch = "wasm32")]
use crate::application::services::font_worker;
use crate::application::state::workspace::Workspace;

/// One export in progress.
#[derive(Clone)]
pub(crate) struct ExportJob {
    /// Filled once by the worker and consumed by the Xilem pump.
    pub(crate) finished: Arc<Mutex<Option<Result<String, String>>>>,
}

/// Formats the native editor can write.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ExportFormat {
    #[default]
    TrueType,
    Woff2,
}

#[cfg(not(target_arch = "wasm32"))]
impl ExportFormat {
    pub(crate) const ALL: [Self; 2] = [Self::TrueType, Self::Woff2];

    pub(crate) fn extension(self) -> &'static str {
        match self {
            Self::TrueType => "ttf",
            Self::Woff2 => "woff2",
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::TrueType => "TrueType",
            Self::Woff2 => "WOFF2",
        }
    }

    fn destination(self, mut path: PathBuf) -> Result<PathBuf, String> {
        let correct = match path.extension() {
            Some(extension) => {
                extension.eq_ignore_ascii_case(std::ffi::OsStr::new(self.extension()))
            }
            None => path.set_extension(self.extension()),
        };
        if correct {
            Ok(path)
        } else {
            Err(format!(
                "Choose a .{} destination for {} export.",
                self.extension(),
                self.name()
            ))
        }
    }
}

/// The options captured by one native export.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub(crate) struct ExportSettings {
    pub(crate) format: ExportFormat,
    pub(crate) compile: ExportCompileOptions,
    pub(crate) instance: Option<String>,
    pub(crate) check_google_fonts: bool,
    pub(crate) hoi_tolerance: f64,
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            format: ExportFormat::default(),
            compile: ExportCompileOptions::default(),
            instance: None,
            check_google_fonts: false,
            hoi_tolerance: HoiBakeOptions::default().source_tolerance,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl ExportSettings {
    pub(crate) fn hoi_bake_options(&self) -> HoiBakeOptions {
        HoiBakeOptions {
            source_tolerance: self.hoi_tolerance,
            ..HoiBakeOptions::default()
        }
    }

    fn compile_options(&self) -> ExportCompileOptions {
        ExportCompileOptions {
            produce_varc_table: self.instance.is_none() && self.compile.produce_varc_table,
            ..self.compile
        }
    }

    fn suggested_filename(&self, stem: &str) -> String {
        let extension = self.format.extension();
        if let Some(instance) = &self.instance {
            let suffix: String = instance
                .chars()
                .map(|character| {
                    if character.is_alphanumeric() || matches!(character, '-' | '_') {
                        character
                    } else {
                        '-'
                    }
                })
                .collect();
            return format!("{stem}-{suffix}.{extension}");
        }
        format!("{stem}.{extension}")
    }
}

/// Document-local export panel settings and the most recent outcome.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub(crate) struct ExportPanel {
    /// When open, the inspector's previous collapsed state.
    pub(crate) open: Option<bool>,
    pub(crate) settings: ExportSettings,
    pub(crate) result: Option<Result<String, String>>,
}

#[cfg(not(target_arch = "wasm32"))]
fn export_native(
    snapshot: Project,
    path: PathBuf,
    settings: ExportSettings,
    overwrite: bool,
) -> Result<String, String> {
    // Observe the destination before starting compilation so a concurrent write is detected.
    let expected = if overwrite {
        let (bytes, _) = guarded_file::read_regular(&path, usize::MAX)
            .map_err(|error| format!("{}: {error:?}", path.display()))?;
        Some(guarded_file::revision(&bytes))
    } else {
        None
    };
    let (font, hoi_report) = if let Some(name) = &settings.instance {
        (
            snapshot
                .named_instance_snapshot(name)
                .map_err(String::from)?,
            None,
        )
    } else if !snapshot.hoi_trajectories().unwrap_or_default().is_empty() {
        let (font, report) = snapshot
            .babelfont_snapshot_with_hoi(settings.hoi_bake_options())
            .map_err(String::from)?;
        (font, Some(report))
    } else {
        (snapshot.babelfont_snapshot().map_err(String::from)?, None)
    };
    let compiled = CompiledFont::export(font, settings.compile_options()).map_err(String::from)?;
    let woff2;
    let bytes = match settings.format {
        ExportFormat::TrueType => compiled.bytes.as_slice(),
        ExportFormat::Woff2 => {
            woff2 = compiled.woff2_bytes().map_err(String::from)?;
            woff2.as_slice()
        }
    };
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    guarded_file::write_guarded(
        directory,
        &path,
        bytes,
        expected.as_deref(),
        usize::MAX,
        ".runebender-export",
        guarded_file::FileMode::Normal,
    )
    .map_err(|error| format!("{}: {error:?}", path.display()))?;
    let mut message = format!("Exported {}", path.display());
    if let Some(report) = hoi_report {
        let noun = if report.generated_layers == 1 {
            "layer"
        } else {
            "layers"
        };
        message.push_str(&format!(
            " · baked {} HOI {noun} (≤ {:.2} u)",
            report.generated_layers, report.source_error_bound
        ));
    }
    if settings.check_google_fonts {
        use runebender::analysis::fontspector;
        use runebender::analysis::google_fonts::{QaProfile, Severity};

        let input = fontspector::compiled_filename(&compiled.bytes);
        let bytes = Arc::unwrap_or_clone(compiled.bytes);
        let qa = fontspector::inspect(QaProfile::GoogleFonts, vec![(input, bytes)]);
        match qa {
            Ok(findings) => {
                let failures = findings
                    .iter()
                    .filter(|finding| matches!(finding.severity, Severity::Fail | Severity::Error))
                    .count();
                let warnings = findings
                    .iter()
                    .filter(|finding| finding.severity == Severity::Warn)
                    .count();
                message.push_str(&format!(
                    "\nGoogle Fonts QA reported {failures} failures or errors and {warnings} warnings."
                ));
            }
            Err(error) => message.push_str(&format!("\nGoogle Fonts QA could not run. {error}")),
        }
    }
    Ok(message)
}

#[cfg(not(target_arch = "wasm32"))]
impl Workspace {
    /// Show the native export settings without changing the active editor or font.
    pub(crate) fn command_export(&mut self) {
        self.export.open.get_or_insert(self.right_collapsed);
        self.right_collapsed = false;
    }

    pub(crate) fn close_export(&mut self) {
        if let Some(was_collapsed) = self.export.open.take() {
            self.right_collapsed = was_collapsed;
        }
    }

    /// Select the destination, then compile the current edits in the background.
    pub(crate) fn choose_export_destination(&mut self) {
        if self.jobs.export_job.is_some() {
            return;
        }
        let settings = self.export.settings.clone();
        let source = self.font.document_source();
        let directory = source.parent().unwrap_or_else(|| Path::new("."));
        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        let suggested = settings.suggested_filename(&stem);
        let Some(path) = super::dialogs::save_font_export(
            directory,
            &suggested,
            settings.format.name(),
            settings.format.extension(),
        ) else {
            return;
        };
        // A platform picker can omit the extension. Its overwrite decision only
        // authorizes the exact filename it returned.
        let overwrite = path.extension().is_some() && std::fs::symlink_metadata(&path).is_ok();
        let path = match settings.format.destination(path) {
            Ok(path) => path,
            Err(error) => {
                self.record_export_result(Err(error));
                return;
            }
        };
        if path == source
            || std::fs::canonicalize(&path)
                .ok()
                .zip(std::fs::canonicalize(source).ok())
                .is_some_and(|(destination, source)| destination == source)
        {
            self.record_export_result(Err(
                "Choose a destination separate from the open source font.".into(),
            ));
            return;
        }
        let snapshot = self.font.project.snapshot_for_worker();
        let finished = Arc::new(Mutex::new(None));
        let worker = finished.clone();
        let notifications = self.notifications.clone();
        std::thread::spawn(move || {
            let result = export_native(snapshot, path, settings, overwrite);
            *worker.lock().unwrap_or_else(|error| error.into_inner()) = Some(result);
            notifications
                .ready(crate::application::state::workspace::notifications::BackgroundJob::Export);
        });
        self.jobs.export_job = Some(ExportJob { finished });
        self.export.result = None;
        self.note = "Exporting…".into();
    }

    /// Copy the full diagnostic report, including the compiler's line formatting.
    pub(crate) fn copy_export_diagnostics(&mut self) {
        use copypasta::ClipboardProvider as _;

        let Some(Err(report)) = self.export.result.as_ref() else {
            return;
        };
        self.note = match copypasta::ClipboardContext::new()
            .and_then(|mut clipboard| clipboard.set_contents(report.clone()))
        {
            Ok(()) => "Copied export diagnostics".into(),
            Err(error) => format!("Clipboard: {error}"),
        };
    }

    fn record_export_result(&mut self, result: Result<String, String>) {
        self.note = match &result {
            Ok(message) => message.clone(),
            Err(_) => "Export failed. See Export diagnostics.".into(),
        };
        self.export.result = Some(result);
    }
}

#[cfg(target_arch = "wasm32")]
impl Workspace {
    /// Download a TrueType snapshot of unsaved edits without saving source files.
    pub(crate) fn command_export(&mut self) {
        self.start_browser_export("ttf");
    }

    /// Download a WOFF2 snapshot of unsaved edits without saving source files.
    pub(crate) fn command_export_woff2(&mut self) {
        self.start_browser_export("woff2");
    }

    fn start_browser_export(&mut self, extension: &str) {
        if self.jobs.export_job.is_some() {
            self.note = "an export is already running".into();
            return;
        }
        let snapshot = match self.font.project.babelfont_snapshot() {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.note = format!("Export failed: {error}");
                return;
            }
        };
        let encoded = match serde_json::to_vec(&snapshot) {
            Ok(encoded) => encoded,
            Err(error) => {
                self.note = format!("Export failed: {error}");
                return;
            }
        };
        let source = self.font.document_source();
        let name = format!(
            "{}.{extension}",
            source.file_stem().unwrap_or_default().to_string_lossy()
        );
        let finished = Arc::new(Mutex::new(None));
        let worker = finished.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let result = font_worker::download_export(&name, encoded)
                .await
                .map(|_| format!("Exported {name}"))
                .map_err(|error| error.as_string().unwrap_or_else(|| format!("{error:?}")));
            *worker.lock().unwrap_or_else(|error| error.into_inner()) = Some(result);
            font_worker::export_finished();
        });
        self.jobs.export_job = Some(ExportJob { finished });
        self.note = "Exporting…".into();
    }
}

impl Workspace {
    /// Consume the worker result posted by the Xilem pump.
    pub(crate) fn export_pump(&mut self) {
        let Some(job) = self.jobs.export_job.as_ref() else {
            return;
        };
        let result = job
            .finished
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some(result) = result {
            #[cfg(not(target_arch = "wasm32"))]
            self.record_export_result(result);
            #[cfg(target_arch = "wasm32")]
            {
                self.note = result.unwrap_or_else(|error| format!("Export failed: {error}"));
            }
            self.jobs.export_job = None;
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::application::state::workspace::AppState;

    #[test]
    fn native_export_destination_follows_the_selected_format() {
        assert_eq!(
            ExportFormat::Woff2
                .destination(PathBuf::from("Example"))
                .unwrap(),
            PathBuf::from("Example.woff2")
        );
        assert_eq!(
            ExportFormat::TrueType
                .destination(PathBuf::from("Example.TTF"))
                .unwrap(),
            PathBuf::from("Example.TTF")
        );
        assert!(
            ExportFormat::TrueType
                .destination(PathBuf::from("Example.otf"))
                .is_err()
        );
    }

    #[test]
    fn a_named_export_masks_variable_component_tables_and_suggests_a_leaf_filename() {
        let settings = ExportSettings {
            format: ExportFormat::Woff2,
            instance: Some("Bold/Condensed".into()),
            check_google_fonts: false,
            compile: ExportCompileOptions {
                production_names: false,
                produce_varc_table: true,
            },
            ..ExportSettings::default()
        };
        assert!(!settings.compile_options().produce_varc_table);
        assert!(!settings.compile_options().production_names);
        assert_eq!(
            settings.suggested_filename("Example"),
            "Example-Bold-Condensed.woff2"
        );
    }

    #[test]
    fn workspace_retains_multiline_compiler_diagnostics_after_pumping() {
        let mut app = AppState::open(None);
        let workspace = app.workspace.as_mut().unwrap();
        let message =
            "features.fea:2: error: unknown lookup\n  lookup Unknown;\n         ^^^^^^^\n";
        let error = runebender::font::compiler::CompileError::Features {
            message: message.into(),
            diagnostics: Vec::new(),
        };
        workspace.jobs.export_job = Some(ExportJob {
            finished: Arc::new(Mutex::new(Some(Err(error.into())))),
        });
        workspace.export_pump();
        assert_eq!(workspace.export.result, Some(Err(message.into())));
        assert_eq!(workspace.note, "Export failed. See Export diagnostics.");
        assert!(workspace.jobs.export_job.is_none());
    }

    #[test]
    fn native_variable_export_respects_hoi_tolerance_and_reports_baked_layers() {
        let default_settings = ExportSettings::default();
        assert!(
            (default_settings.hoi_tolerance - 0.25).abs() <= 1e-12,
            "default export HOI tolerance is 0.25 font units"
        );
        assert!(
            (default_settings.hoi_bake_options().source_tolerance - 0.25).abs() <= 1e-12,
            "hoi_bake_options forwards hoi_tolerance"
        );

        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets/font-sources/variable-fonts/HOIShapes/HOIShapes.designspace");
        let mut project = Project::load(&source).expect("load HOIShapes fixture");
        let interval = project
            .hoi_intervals("box")
            .expect("box intervals")
            .remove(0);
        let mut record = project
            .hoi_connections("box", &interval)
            .expect("box connections")
            .remove(0);
        let [p0, _, _, p1] = project
            .hoi_trajectory_geometry(&record)
            .expect("trajectory geometry");
        record.controls = runebender::font::hoi::apply_hoi_curve_preset(
            [p0.x, p0.y],
            [p1.x, p1.y],
            record.controls,
            runebender::font::hoi::HoiCurvePreset::ArcCw,
        );
        project
            .set_hoi_trajectories(&[record])
            .expect("install curved HOI trajectory");

        let compact_settings = ExportSettings {
            hoi_tolerance: 0.5,
            ..ExportSettings::default()
        };
        let fine_settings = ExportSettings {
            hoi_tolerance: 0.1,
            ..ExportSettings::default()
        };
        let (_, compact_report) = project
            .babelfont_snapshot_with_hoi(compact_settings.hoi_bake_options())
            .expect("compact HOI bake");
        let (_, fine_report) = project
            .babelfont_snapshot_with_hoi(fine_settings.hoi_bake_options())
            .expect("fine HOI bake");
        assert!(
            fine_report.generated_layers > compact_report.generated_layers,
            "tighter HOI tolerance must bake more glyph-local layers"
        );
        assert!(
            fine_report.source_error_bound <= 0.1,
            "fine HOI bake respects 0.1 u bound"
        );

        let dir = tempfile::tempdir().expect("temp export directory");
        let output = dir.path().join("HOIShapes-fine.ttf");
        let summary = export_native(
            project.snapshot_for_worker(),
            output.clone(),
            fine_settings,
            false,
        )
        .expect("native variable HOI export");
        assert!(
            output.is_file(),
            "native variable export writes the compiled binary"
        );
        assert!(
            summary.contains(&format!(
                " · baked {} HOI layers (≤ {:.2} u)",
                fine_report.generated_layers, fine_report.source_error_bound
            )),
            "export summary reports baked HOI layer count and error bound: {summary}"
        );
    }
}
