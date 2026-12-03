// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Files: opening a project, reloading it when the sources change, saving, and a new font.

use crate::application::design;
use crate::application::design::controls::icon_button::CommandHintOwner;
use crate::application::design::theme::Palette;
use crate::application::editor::session::Session;
use crate::application::editor::tools::{
    chat, graph, local_ai, scripts, sketch, voice, weight_debt,
};
use crate::application::font_model::FontModel;
use crate::application::launch_options::LaunchOptions;
use crate::application::view::canvas;
use crate::application::view::canvas::grid::cells_of;
use crate::application::view::panels::sections::metric_bufs;
use crate::application::view::panels::tabs::Rail;
use crate::application::workspace::{Mode, Sel, Sort, Tab, TextContext, Tool, Workspace};
#[cfg(not(target_arch = "wasm32"))]
use crate::application::{
    font_model::{background_documents, submit_document_job},
    workspace::{
        AppState, OpenedFont, PendingOpen, PendingWorkspaceIo, SavedFont, WorkspaceIoResult,
    },
};
use runebender::GlyphCategory;
use runebender::outline::glyph_paths::round_units;
use std::borrow::Cow;
use std::hash::{Hash, Hasher};
use std::path::Path as FsPath;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Choice when a save would replace changes observed on disk.
#[derive(Clone, Copy)]
pub(crate) enum SaveConflict {
    Overwrite,
    SaveAs,
    Cancel,
}

#[cfg(not(target_arch = "wasm32"))]
struct SaveResult {
    current: bool,
    retargeted: bool,
    error: Option<String>,
    overwritten: bool,
    directory: Option<std::path::PathBuf>,
}

/// The next identity for an in-memory document session.
///
/// This is deliberately process-local: background jobs only need to tell a
/// replacement workspace from the one that launched them.
static NEXT_DOCUMENT_ID: AtomicU64 = AtomicU64::new(1);
/// Stable identities for widget-owned text buffers parked in editor tabs.
pub(crate) static NEXT_TEXT_CONTEXT_ID: AtomicU64 = AtomicU64::new(1);

fn source_roots(font: &FontModel) -> Vec<std::path::PathBuf> {
    with_family_config(project_roots(&font.project), font.family_build.as_deref())
}

fn with_family_config(
    mut roots: Vec<std::path::PathBuf>,
    family: Option<&runebender::formats::gftools_config::FamilyBuild>,
) -> Vec<std::path::PathBuf> {
    if let Some(family) = family {
        roots.push(family.path.clone());
        roots.sort();
        roots.dedup();
    }
    roots
}

fn reload_path(font: &FontModel) -> &FsPath {
    font.family_build
        .as_ref()
        .map_or_else(|| font.document_source(), |family| family.path.as_path())
}

fn project_roots(project: &runebender::font::project::Project) -> Vec<std::path::PathBuf> {
    let mut roots: Vec<_> = project
        .document_sources()
        .map(|source| source.path().to_owned())
        .collect();
    roots.extend(project.export_source().map(ToOwned::to_owned));
    if let Ok(dependencies) = project.feature_dependency_paths() {
        roots.extend(dependencies);
    }
    roots.sort();
    roots.dedup();
    roots
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn open_document(path: &FsPath) -> Result<OpenedFont, String> {
    let font = FontModel::open(path)?;
    let roots = source_roots(&font);
    let fingerprint = source_fingerprint(&roots);
    Ok(OpenedFont {
        font,
        roots,
        fingerprint,
    })
}

/// A value that changes when a source file is added, removed, resized or rewritten.
///
/// It compares what is on disk with what was opened or last saved. A file rewritten with the
/// same bytes still counts as changed, because its modification time moves.
fn source_fingerprint(roots: &[std::path::PathBuf]) -> u64 {
    fn hash_path(path: &FsPath, state: &mut std::collections::hash_map::DefaultHasher) {
        path.hash(state);
        let metadata = std::fs::symlink_metadata(path);
        if metadata.as_ref().is_ok_and(std::fs::Metadata::is_dir) {
            let mut entries: Vec<_> = std::fs::read_dir(path)
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .collect();
            entries.sort();
            for entry in entries {
                hash_path(&entry, state);
            }
        } else {
            // A file's length and modification time stand for its contents. Reading every
            // glyph file took as long as opening the font, at open and twice per save.
            match metadata {
                Ok(metadata) => {
                    metadata.len().hash(state);
                    metadata.modified().ok().hash(state);
                }
                Err(error) => error.kind().hash(state),
            }
        }
    }

    let mut state = std::collections::hash_map::DefaultHasher::new();
    for root in roots {
        root.hash(&mut state);
        let canonical = root.canonicalize().ok();
        hash_path(canonical.as_deref().unwrap_or(root), &mut state);
    }
    state.finish()
}

#[cfg(not(target_arch = "wasm32"))]
impl AppState {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn begin_open(
        &mut self,
        path: &std::path::Path,
        apply_launch_options: bool,
    ) -> bool {
        if self
            .workspace
            .as_ref()
            .is_some_and(Workspace::file_save_running)
        {
            self.file_notice("Wait for the save to finish before opening another font".into());
            return false;
        }
        let label = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        let label = format!("Opening {label}…");
        let path = path.to_owned();
        let job = submit_document_job(move || open_document(&path));
        match job {
            Ok(job) => {
                self.opening = Some(PendingOpen {
                    job,
                    replaced: self.document_identity(),
                    apply_launch_options,
                    startup_notice: None,
                    replaced_modified: self
                        .workspace
                        .as_ref()
                        .is_some_and(|workspace| workspace.modified),
                    replaced_feature_draft: self
                        .workspace
                        .as_ref()
                        .filter(|workspace| workspace.inspector.features_edited)
                        .map(|workspace| workspace.inspector.features_buf.clone()),
                });
                self.file_notice(label);
                true
            }
            Err(error) => {
                self.file_notice(format!("Could not start open: {error}"));
                false
            }
        }
    }
}

impl Workspace {
    pub(crate) fn open(path: &FsPath) -> Result<Self, String> {
        Self::from_model(FontModel::open(path)?)
    }

    /// Create the workspace of a font with the launch options of this process.
    pub(crate) fn from_model(font: FontModel) -> Result<Self, String> {
        Self::new(font, LaunchOptions::current())
    }

    /// Create the workspace of a font with these launch options.
    pub(crate) fn new(font: FontModel, options: &LaunchOptions) -> Result<Self, String> {
        let source_roots = source_roots(&font);
        let source_fingerprint = source_fingerprint(&source_roots);
        Self::new_prepared(font, options, source_roots, source_fingerprint)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn from_opened(
        opened: OpenedFont,
        apply_launch_options: bool,
    ) -> Result<Self, String> {
        let options = LaunchOptions::current();
        let mut workspace =
            Self::new_prepared(opened.font, options, opened.roots, opened.fingerprint)?;
        if apply_launch_options {
            options.apply(&mut workspace);
        }
        Ok(workspace)
    }

    fn new_prepared(
        font: FontModel,
        options: &LaunchOptions,
        source_roots: Vec<std::path::PathBuf>,
        source_fingerprint: u64,
    ) -> Result<Self, String> {
        let modified = font.project.is_modified();
        let features_buf = font.feature_text().to_owned();
        // A Glyphs or Fontra source opens through UFOs; say what the conversion left out.
        let import_note = match font.project.import_warnings() {
            [] => String::new(),
            warnings => {
                for warning in warnings {
                    tracing::warn!(%warning, "Source import skipped an unreadable item");
                }
                format!(
                    "Opened with {} unread item(s), listed in the terminal: {}",
                    warnings.len(),
                    warnings[0]
                )
            }
        };
        let theme_id = crate::application::platform::themes::catalog().initial_id();
        let palette = Arc::new(Palette::load(theme_id));
        let cells = Arc::new(cells_of(&font, &palette));
        let first =
            font.index_of("A")
                .or_else(|| font.index_of("a"))
                .or(if font.glyphs.is_empty() {
                    None
                } else {
                    Some(0)
                });
        // An empty UFO is a valid document. The overview does not use an
        // editor session, but the workspace keeps one ready for views that
        // share its type; `new_glyph` replaces this inactive session before
        // switching to editor mode.
        let session = match first {
            Some(index) => Arc::new(
                Session::new_from_model(&font, &font.glyphs[index].name).ok_or("glyph missing")?,
            ),
            None => Arc::new(Session::inactive_from_model(&font)),
        };
        // For headless screenshots: optionally select all points.
        // (set later, after session is final)

        let start_cat = options.category.as_deref();
        let start_script = options.script_group;
        let (mode, open) = match options.open.as_deref().and_then(|n| font.index_of(n)) {
            Some(i) => (Mode::Editor(i), Some(i)),
            None => (Mode::Overview, None),
        };
        let session = match open {
            Some(i) => Arc::new(
                Session::new_from_model(&font, &font.glyphs[i].name)
                    .unwrap_or_else(|| (*session).clone()),
            ),
            None => session,
        };
        // Snap sliders to the active master's location (Glyphs behavior), so
        // opening a master shows no interpolation overlay until you move one.
        let mut axis_values: Vec<f64> = if font.axes.is_empty() {
            Vec::new()
        } else {
            font.master_axis_values(font.active())
        };
        // Headless overrides let a render show a state that normally takes
        // clicks to reach.
        let reference_buf = options.reference.clone();
        // GPUI exposes background layers by default. Keep a headless override
        // for captures that need to exercise the disabled toggle.
        let show_background = options.show_background;
        let view = options.view;
        for (tag, value) in &options.axis {
            if let Some(i) = font
                .axes
                .iter()
                .position(|a| a.tag == *tag || a.name == *tag)
            {
                axis_values[i] = value.clamp(font.axes[i].min, font.axes[i].max);
            }
        }
        // Seed the Name/Unicode fields from the glyph actually shown
        // (the opened one in editor mode, else the first).
        let shown = open.or(first);
        let first_name = shown
            .and_then(|index| font.glyphs.get(index))
            .map(|glyph| glyph.name.clone())
            .unwrap_or_default();
        let (kern1, kern2) = (
            font.kern_group(&first_name, true),
            font.kern_group(&first_name, false),
        );
        let first_uni = shown
            .and_then(|index| font.glyphs.get(index))
            .and_then(|glyph| glyph.codepoint)
            .map(|c| format!("{:04X}", c as u32))
            .unwrap_or_default();
        let initial_text = options.text.clone();
        let tool = options.tool;
        let has_text_session = tool == Tool::Text || !initial_text.is_empty();
        let sketch = Arc::new(std::sync::Mutex::new(sketch::SketchLayer::new(
            first_name.clone(),
            font.active(),
            session.advance(),
        )));
        #[cfg(not(target_arch = "wasm32"))]
        let notifications = crate::application::workspace::notifications::Notifications::default();
        let mut app = Self {
            #[cfg(not(target_arch = "wasm32"))]
            notifications: notifications.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            disk_watch: crate::application::workspace::watch::DiskWatch::default(),
            fullscreen: false,
            document_id: NEXT_DOCUMENT_ID.fetch_add(1, Ordering::Relaxed),
            font,
            palette,
            cells,
            interp_preview_cache: std::cell::RefCell::new(None),
            mode,
            selected: open.or(first),
            multi_selected: Arc::new(std::collections::HashSet::new()),
            history_views: std::collections::BTreeMap::default(),
            detail: false,
            list: options.list,
            rail: Rail::Glyphs,
            text_dir: None,
            text_feature_overrides: options
                .text_features_disabled
                .iter()
                .map(|tag| (tag.clone(), false))
                .collect(),
            panel_shape_feature: None,
            text_script: options.text_script.clone(),
            text_language: options.text_language.clone(),
            // Headless frames can start with a dock folded away:
            // `RUNEBENDER_HIDDEN_DOCKS=left,right`.
            left_collapsed: options.hidden_docks.iter().any(|d| d == "left"),
            right_collapsed: options.hidden_docks.iter().any(|d| d == "right"),
            #[cfg(not(target_arch = "wasm32"))]
            export: super::export::ExportPanel::default(),
            // Headless frames can start with sections folded:
            // `RUNEBENDER_COLLAPSED=Kerning,Groups`.
            collapsed: {
                let mut set: std::collections::HashSet<_> =
                    options.collapsed.iter().cloned().map(Cow::Owned).collect();
                // Axes and Masters start expanded together in the Axes tab.
                set.extend(
                    [
                        "Global Scripts",
                        "Filters",
                        "Sidebar Waterfall",
                        "Basic Latin",
                        "Basic Arabic",
                        "Basic Hebrew",
                        "Coordinates",
                        "Transformations",
                        "Curves",
                        "Font info",
                        "Dimensions",
                        "Advanced",
                        "Kerning",
                        "Groups",
                        "Compare",
                        "Features",
                        "Layers",
                        "Related",
                        "Mark",
                        "Shaping",
                        "Path Operations",
                        "Background",
                        "Measure",
                    ]
                    .map(Cow::Borrowed),
                );
                // A headless start on a script or category shows its group.
                if start_script.is_some() {
                    set.remove("Global Scripts");
                }
                if start_cat.is_some() {
                    set.remove("Categories");
                }
                set
            },
            clipboard: Vec::new(),
            show_background,
            show_mark_cloud: options.mark_cloud,
            image_cache: Arc::default(),
            image_adjust: crate::application::editor::tools::trace::ImageAdjust::default(),
            trace: runebender::formats::image_trace::PlacedTraceOptions::default(),
            tabs: first
                .map(|_| Tab {
                    text_context_id: NEXT_TEXT_CONTEXT_ID.fetch_add(1, Ordering::Relaxed),
                    session: session.clone(),
                    tool: Tool::Select,
                    text_context: TextContext::default(),
                })
                .into_iter()
                .collect(),
            active_tab: 0,
            inspector: crate::application::workspace::InspectorDrafts {
                layer_name_buf: "sketch".into(),
                advance_buf: format!("{}", round_units(session.advance())),
                lsb_buf: metric_bufs(&session).0,
                rsb_buf: metric_bufs(&session).1,
                kern1_buf: kern1,
                kern2_buf: kern2,
                reference_buf,
                component_base_buf: String::new(),
                name_buf: first_name,
                label_buf: None,
                image_height_buf: None,
                image_x_buf: None,
                image_y_buf: None,
                trace_threshold_buf: String::new(),
                unicode_buf: first_uni,
                coord_quadrant: runebender::outline::path::Quadrant::Center,
                coord_bounds: None,
                coord_x_buf: String::new(),
                anchor_name_draft: None,
                coord_y_buf: String::new(),
                coord_w_buf: String::new(),
                coord_h_buf: String::new(),
                slant_buf: String::new(),
                stroke_buf: String::new(),
                offset_buf: String::new(),
                extrude_buf: String::new(),
                roughen_buf: String::new(),
                roughen_seed: 0,
                kern_filter_buf: String::new(),
                kern_first_buf: String::new(),
                kern_second_buf: String::new(),
                kern_value_buf: String::new(),
                group_name_buf: String::new(),
                features_buf,
                features_edited: false,
                features_status: None,
            },
            session,
            interpolation:
                crate::application::editor::tools::interpolation::InterpolationState::default(),
            tool,
            tool_before_space_pan: None,
            sketch,
            editor_focus: Arc::new(std::sync::Mutex::new(None)),
            command_hint_owner: CommandHintOwner::default(),
            modified,
            untitled: false,
            source_roots,
            source_fingerprint,
            note: import_note,
            ui_actions: Vec::new(),
            ui_action_sequence: 0,
            view,
            initial_text,
            has_text_session,
            cell_size: 96.0,
            rail_cell_size: design::RAIL_CELL_SIZE,
            axis_values,
            text_proof_selection: None,
            review: crate::application::editor::tools::review::ReviewState::default(),
            reference_layers: std::collections::HashSet::new(),
            visible_layers: std::collections::BTreeSet::new(),
            show_all_masters: false,
            sample_index: 0,
            graph: graph::GraphState::default(),
            #[cfg(unix)]
            live_graph: None,
            pieces: crate::application::pieces::PieceCache::default(),
            model: crate::application::platform::model::ModelState::default(),
            debt: weight_debt::WeightDebtState::default(),
            scripts: scripts::ScriptsState::default(),
            #[cfg(unix)]
            live: runebender::automation::live_socket::Server::start_notifying(move || {
                notifications
                    .ready(crate::application::workspace::notifications::BackgroundJob::Live);
            })
            .map_err(|e| eprintln!("Live tools unavailable: {e}"))
            .ok(),
            #[cfg(unix)]
            pending_live_approval: None,
            #[cfg(unix)]
            agent_sessions: std::collections::BTreeMap::new(),
            #[cfg(unix)]
            proof_jobs: super::live_proofs::LiveProofSession::default(),
            filters: crate::application::workspace::FilterState {
                filtered: std::cell::RefCell::new(None),
                filter: String::new(),
                sel: match start_script {
                    Some(index) => Sel::Language(index),
                    None => Sel::Category(match start_cat {
                        Some("Number") => GlyphCategory::Number,
                        Some("Symbol") => GlyphCategory::Symbol,
                        Some("Mark") => GlyphCategory::Mark,
                        _ => GlyphCategory::All,
                    }),
                },
                sort: Sort::Name,
                expanded_categories: std::collections::HashSet::new(),
                // Headless frames can start with a script group open:
                // `RUNEBENDER_SCRIPT=Hebrew`. The selection follows below.
                expanded_scripts: start_script.into_iter().collect(),
                search_regex: false,
                search_re: None,
                search_mode: 0,
                search_case: false,
            },
            preview: crate::application::workspace::PreviewState {
                // An empty override previews the active glyph itself, which is
                // GPUI's resting edit state. Shaping text remains opt-in through
                // the inspector, sample commands, or the headless environment.
                proof_drag_gap: None,
                preview_text: options.preview_text.clone().unwrap_or_default(),
                preview_blur: options.preview_blur,
                preview_visible: true,
                preview_invert: options.preview_invert,
                proof_view: options.proof_view.is_some(),
                proof_samples: crate::application::platform::proof_samples::ProofSamples::default(),
                panel_sample: None,
                panel_proof_size: canvas::specimen::LIVE_EM_DEFAULT,
                panel_vertical: false,
                preview_view: crate::application::pieces::PreviewView::default(),
            },
            jobs: crate::application::workspace::BackgroundJobs {
                export_job: None,
                qa: crate::application::workspace::QaState::default(),
                script_jobs: None,
                #[cfg(not(target_arch = "wasm32"))]
                file_job: None,
            },
            ai_tools: crate::application::workspace::AiToolsState {
                sketch_trace: None,
                sketch_models: crate::application::local_models::discover(),
                sketch_selected_model: "virtua-12m-v1".into(),
                // A designer's sketch supplies the form; letter identity must not replace it.
                sketch_identity: 0.0,
                train: crate::application::platform::train::TrainState::default(),
                ai: local_ai::LocalAiState::default(),
                shapes: crate::application::editor::tools::ai_shapes::AiShapesState::default(),
                chat: chat::ChatState::default(),
                voice: voice::VoiceState::default(),
            },
        };
        app.park();
        app.init_graph();
        if app.font.project.is_neural() {
            app.refresh_model_versions();
        }
        app.rescan_models();
        app.scan_chat_models();
        app.refresh_proposals();
        options.apply_to_document(&mut app);
        Ok(app)
    }

    /// Saves the live document and reports whether the disk now matches it.
    pub(crate) fn save(&mut self) -> bool {
        self.save_with_conflict(super::dialogs::save_conflict)
    }

    /// Start the desktop save without making the current geometry unavailable for editing.
    pub(crate) fn request_save(&mut self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if background_documents() {
            if self.untitled {
                return self.command_save_as();
            }
            return self.start_save_job(None, None);
        }
        self.save()
    }

    /// Publish a Save As copy on the desktop worker or synchronously in a headless host.
    pub(crate) fn request_save_as(&mut self, directory: &FsPath) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if background_documents() {
            return self.start_save_job(Some(directory.to_owned()), None);
        }
        self.save_as_to(directory)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn start_save_job(
        &mut self,
        directory: Option<std::path::PathBuf>,
        overwrite: Option<u64>,
    ) -> bool {
        if self.inspector.features_edited {
            self.note = "Apply or Revert feature edits before saving".into();
            return false;
        }
        if self.session.gesture_in_progress() {
            self.note = "Finish the current edit before saving".into();
            return false;
        }
        if self.jobs.file_job.as_ref().is_some_and(|job| job.save) {
            self.note = "A save is already running".into();
            return false;
        }
        let mut project = self.font.project.snapshot_for_worker();
        let family = self.font.family_build.clone();
        let revision = project.document_revision();
        let roots = self.source_roots.clone();
        let baseline = self.source_fingerprint;
        let job = submit_document_job(move || {
            let result = if let Some(directory) = &directory {
                project.save_as(directory)
            } else {
                let observed = source_fingerprint(&roots);
                if let Some(allowed) = overwrite {
                    if observed != allowed {
                        return Err("The sources changed again while confirming the save".into());
                    }
                } else if observed != baseline {
                    return Ok(WorkspaceIoResult::Conflict(observed));
                }
                if overwrite.is_some() {
                    project.save_overwriting_disk_changes()
                } else {
                    project.save()
                }
            };
            let roots = with_family_config(
                project_roots(&project),
                family.as_deref().filter(|_| directory.is_none()),
            );
            let fingerprint = source_fingerprint(&roots);
            Ok(WorkspaceIoResult::Saved(Box::new(SavedFont {
                project,
                roots,
                fingerprint,
                directory,
                overwritten: overwrite.is_some(),
                error: result.err().map(Into::into),
            })))
        });
        match job {
            Ok(job) => {
                self.jobs.file_job = Some(PendingWorkspaceIo {
                    job,
                    revision,
                    save: true,
                    feature_draft: None,
                    allow_dirty_reload: false,
                });
                self.note = "Saving…".into();
                true
            }
            Err(error) => {
                self.note = format!("Could not start save: {error}");
                false
            }
        }
    }

    /// Whether a save must finish before this document can be replaced or the window closed.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn file_save_running(&self) -> bool {
        self.jobs.file_job.as_ref().is_some_and(|job| job.save)
    }

    /// Adopt matching I/O results. A save status is returned only when the save chain ended.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn poll_file_job(&mut self) -> Option<bool> {
        let result = self.jobs.file_job.as_ref()?.job.take()?;
        let pending = self
            .jobs
            .file_job
            .take()
            .expect("just polled this file job");
        let current = self.font.project.document_revision() == pending.revision;
        match result {
            Ok(WorkspaceIoResult::Reload(opened)) => {
                if let Some(opened) = opened {
                    let draft = self
                        .inspector
                        .features_edited
                        .then_some(self.inspector.features_buf.as_str());
                    if current
                        && (pending.allow_dirty_reload || !self.modified)
                        && !self.session.gesture_in_progress()
                        && draft == pending.feature_draft.as_deref()
                    {
                        self.install_reload(Self::from_opened(*opened, false));
                    } else {
                        self.note =
                            "Sources changed on disk; Revert to Saved accepts the disk version"
                                .into();
                    }
                }
                None
            }
            Ok(WorkspaceIoResult::Conflict(observed)) => {
                if !current || self.inspector.features_edited || self.session.gesture_in_progress()
                {
                    self.note =
                        "Sources changed on disk. Save again to review the conflict.".into();
                    return Some(false);
                }
                match super::dialogs::save_conflict() {
                    SaveConflict::SaveAs if self.command_save_as() => None,
                    SaveConflict::Overwrite if self.start_save_job(None, Some(observed)) => None,
                    _ => {
                        self.note = "Save cancelled; the sources changed on disk".into();
                        Some(false)
                    }
                }
            }
            Ok(WorkspaceIoResult::Saved(saved)) => {
                Some(self.finish_worker_save(pending.revision, *saved))
            }
            Err(error) => {
                self.note = error;
                pending.save.then_some(false)
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn finish_worker_save(&mut self, revision: u64, saved: SavedFont) -> bool {
        let SaveResult {
            current,
            retargeted,
            error,
            overwritten,
            directory,
        } = self.adopt_worker_save(revision, saved);
        if current && retargeted {
            self.untitled = false;
        }
        if let Some(error) = error {
            self.note = format!("Save failed: {error}");
            return false;
        }
        if !current || self.session.gesture_in_progress() || self.inspector.features_edited {
            self.note = directory.map_or_else(
                || "Saved an earlier revision; newer edits are still unsaved".into(),
                |directory| {
                    format!(
                        "Saved a copy in {}; newer edits remain in this document",
                        directory.display()
                    )
                },
            );
            return false;
        }
        self.modified = false;
        let source = self.font.source();
        let label = source
            .file_name()
            .unwrap_or(source.as_os_str())
            .to_string_lossy();
        self.note = if overwritten {
            format!("Saved {label} over changes made on disk")
        } else {
            format!("Saved {label}")
        };
        true
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn adopt_worker_save(&mut self, revision: u64, saved: SavedFont) -> SaveResult {
        let SavedFont {
            project,
            roots,
            fingerprint,
            directory,
            overwritten,
            error,
        } = saved;
        let retargeted = directory.is_some()
            && error.is_none()
            && !self.inspector.features_edited
            && !self.session.gesture_in_progress();
        let current = if directory.is_none() || retargeted {
            self.font
                .project
                .accept_worker_save(revision, project, retargeted)
        } else {
            false
        };
        // Only adopt an ordinary save baseline if the working UFO save completed.
        // A failed save may have observed unrelated disk changes after admission.
        if error.is_none() && (directory.is_none() || current) {
            if retargeted {
                self.font.family_build = None;
            }
            self.source_roots = roots;
            self.source_fingerprint = fingerprint;
        }
        SaveResult {
            current,
            retargeted,
            error,
            overwritten,
            directory,
        }
    }

    fn save_with_conflict(&mut self, decide: impl FnOnce() -> SaveConflict) -> bool {
        if cfg!(target_arch = "wasm32") {
            self.note = "Edits stay in this tab. Use the desktop app to save fonts.".into();
            return false;
        }
        if self.inspector.features_edited {
            self.note = "Apply or Revert feature edits before saving".into();
            return false;
        }
        if self.untitled {
            return self.command_save_as();
        }
        let observed = source_fingerprint(&self.source_roots);
        let disk_changed = observed != self.source_fingerprint;
        if disk_changed {
            match decide() {
                SaveConflict::SaveAs => return self.command_save_as(),
                SaveConflict::Cancel => {
                    self.note = "Save cancelled; the sources changed on disk".into();
                    return false;
                }
                SaveConflict::Overwrite => {
                    if observed != source_fingerprint(&self.source_roots) {
                        self.note = "The sources changed again while confirming the save".into();
                        return false;
                    }
                }
            }
        }
        let saved = if disk_changed {
            self.font
                .project
                .save_overwriting_disk_changes()
                .map_err(String::from)
        } else {
            self.font.save()
        };
        match saved {
            Ok(()) => {
                self.source_roots = source_roots(&self.font);
                self.source_fingerprint = source_fingerprint(&self.source_roots);
                self.modified = false;
                let source = self.font.source();
                let label = source
                    .file_name()
                    .map(|name| name.to_string_lossy())
                    .unwrap_or_else(|| source.as_os_str().to_string_lossy());
                self.note = if disk_changed {
                    format!("Saved {label} over changes made on disk")
                } else {
                    format!("Saved {label}")
                };
                true
            }
            Err(e) => {
                self.note = format!("Save failed: {e}");
                false
            }
        }
    }

    /// Reload the font from disk, when something else has written it.
    ///
    /// Unsaved work wins: if this editor has edits that are not on disk,
    /// the reload is skipped rather than throwing them away.
    pub(crate) fn reload_from_disk(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if background_documents() {
            self.start_reload_job(false);
            return;
        }
        self.reload_from_disk_inner(false);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn start_reload_job(&mut self, force: bool) {
        if self.file_save_running() || (!force && self.jobs.file_job.is_some()) {
            return;
        }
        if self.untitled {
            self.note = "This new font has no saved version yet".into();
            return;
        }
        let path = reload_path(&self.font).to_path_buf();
        let roots = self.source_roots.clone();
        let baseline = self.source_fingerprint;
        let revision = self.font.project.document_revision();
        let dirty =
            self.modified || self.inspector.features_edited || self.session.gesture_in_progress();
        let job = submit_document_job(move || {
            if !force && source_fingerprint(&roots) == baseline {
                return Ok(WorkspaceIoResult::Reload(None));
            }
            if dirty && !force {
                return Err("Sources changed on disk; Save As preserves your edits, or Revert to Saved accepts disk changes".into());
            }
            open_document(&path).map(|opened| WorkspaceIoResult::Reload(Some(Box::new(opened))))
        });
        match job {
            Ok(job) => {
                self.jobs.file_job = Some(PendingWorkspaceIo {
                    job,
                    revision,
                    save: false,
                    feature_draft: self
                        .inspector
                        .features_edited
                        .then(|| self.inspector.features_buf.clone()),
                    allow_dirty_reload: force,
                });
                if force {
                    self.note = "Reloading…".into();
                }
            }
            Err(error) => self.note = format!("Could not start reload: {error}"),
        }
    }

    fn reload_from_disk_inner(&mut self, force: bool) {
        if self.untitled {
            self.note = "This new font has no saved version yet".into();
            return;
        }
        if !force && source_fingerprint(&self.source_roots) == self.source_fingerprint {
            return;
        }
        if self.modified && !force {
            self.note = "sources changed on disk; Save As preserves your edits, or Revert to Saved accepts disk changes".into();
            return;
        }
        let source = reload_path(&self.font).to_path_buf();
        self.install_reload(Self::open(&source));
    }

    fn install_reload(&mut self, result: Result<Self, String>) {
        // Sessions hold outlines and undo state from the old core project, so
        // re-create them from the fresh font. Viewport, fitted state, and the
        // selected tab are presentation state and remain meaningful after an
        // accepted reload.
        self.park();
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                (
                    tab.text_context_id,
                    tab.session.glyph_name.clone(),
                    tab.session.viewport.clone(),
                    tab.session.fitted,
                    tab.tool,
                    tab.text_context.clone(),
                    index == self.active_tab,
                )
            })
            .collect();
        let was_editor = matches!(self.mode, Mode::Editor(_));
        let active_master = self.font.active();
        let list = self.list;
        let detail = self.detail;
        let left_collapsed = self.left_collapsed;
        let right_collapsed = self.right_collapsed;
        let preview_visible = self.preview.preview_visible;
        let search_mode = self.filters.search_mode;
        let search_case = self.filters.search_case;
        let search_regex = self.filters.search_regex;
        match result {
            Ok(mut fresh) => {
                fresh.font.set_active(active_master);
                fresh.axis_values = fresh.font.master_axis_values(fresh.font.active());
                fresh.set_palette(self.palette.clone());
                fresh.filters.sel = self.filters.sel;
                fresh.filters.sort = self.filters.sort;
                fresh.filters.filter = self.filters.filter.clone();
                fresh.list = list;
                fresh.detail = detail;
                fresh.left_collapsed = left_collapsed;
                fresh.right_collapsed = right_collapsed;
                fresh.preview.preview_visible = preview_visible;
                fresh.filters.search_mode = search_mode;
                fresh.filters.search_case = search_case;
                fresh.filters.search_regex = search_regex;
                fresh.rebuild_search_regex();
                fresh.tabs.clear();
                let mut active_tab = None;
                for (text_context_id, name, viewport, fitted, tool, text_context, was_active) in
                    tabs
                {
                    let Some(mut session) = Session::new_from_model(&fresh.font, &name) else {
                        continue;
                    };
                    session.viewport = viewport;
                    session.fitted = fitted;
                    fresh.tabs.push(Tab {
                        text_context_id,
                        session: Arc::new(session),
                        tool,
                        text_context,
                    });
                    if was_active {
                        active_tab = Some(fresh.tabs.len() - 1);
                    }
                }
                *self = fresh;
                if was_editor {
                    if let Some(index) = active_tab {
                        self.active_tab = index;
                        let (session, tool, text_context) = {
                            let tab = &self.tabs[index];
                            (tab.session.clone(), tab.tool, tab.text_context.clone())
                        };
                        self.session = session;
                        self.tool = tool;
                        self.restore_text_context(text_context);
                        self.selected = self.font.index_of(&self.session.glyph_name);
                        if let Some(selected) = self.selected {
                            self.enter_editor_mode(selected);
                            self.refresh_metric_bufs();
                            self.refresh_coord_bufs();
                        }
                    } else {
                        self.settle_on_overview();
                    }
                }
                self.note = "reloaded".into();
            }
            Err(e) => self.note = e,
        }
    }

    /// Deliberately discard in-memory edits and accept the current source tree.
    pub(crate) fn revert_to_saved(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if background_documents() {
            self.start_reload_job(true);
            return;
        }
        self.reload_from_disk_inner(true);
    }

    /// Establish the newly published Save As destinations as the conflict baseline.
    pub(crate) fn prepare_save_as(&mut self) {
        self.untitled = false;
        self.font.family_build = None;
        self.source_roots = source_roots(&self.font);
        self.source_fingerprint = source_fingerprint(&self.source_roots);
    }

    /// Create a pristine template without writing a temporary UFO or a user's files.
    pub(crate) fn untitled() -> Result<Self, String> {
        // The engine needs a logical source path, but this location is never created.
        // A private namespace prevents unrelated disk files from becoming this document.
        let path = std::env::temp_dir()
            .join(format!(
                "Runebender-Untitled-{}-{}",
                std::process::id(),
                NEXT_DOCUMENT_ID.fetch_add(1, Ordering::Relaxed),
            ))
            .join("Untitled.ufo");
        let mut project = runebender::font::project::Project::new_font(path);
        // Establish the template as the edit baseline, independently of its unsaved location.
        // Save As exports the entire project even before the first edit.
        project.mark_saved();
        let mut workspace = Self::from_model(FontModel::from_project(project))?;
        workspace.untitled = true;
        Ok(workspace)
    }

    /// Replace a clean document with an in-memory Latin Core template.
    pub(crate) fn new_font(&mut self) {
        if self.modified {
            self.note = "Save or discard changes before creating a new font".into();
            return;
        }
        match Self::untitled() {
            Ok(mut fresh) => {
                fresh.set_palette(self.palette.clone());
                *self = fresh;
            }
            Err(e) => self.note = e,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use masonry::kurbo::Point;

    #[test]
    fn a_reloaded_family_keeps_its_builder_config() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Fixture.ufo");
        let mut font = norad::Font::new();
        font.default_layer_mut()
            .insert_glyph(norad::Glyph::new("A"));
        font.save(&path).unwrap();
        let config = directory.path().join("config.yaml");
        std::fs::write(&config, "sources: [Fixture.ufo]\nfamilyName: Initial\n").unwrap();

        let mut workspace = Workspace::open(&config).unwrap();
        assert!(workspace.save_with_conflict(|| SaveConflict::Cancel));
        assert!(
            workspace
                .source_roots
                .contains(&config.canonicalize().unwrap())
        );
        std::fs::write(
            &config,
            "sources: [Fixture.ufo]\nfamilyName: Revised Family\n",
        )
        .unwrap();
        workspace.reload_from_disk_inner(false);

        let family = workspace.font.family_build.as_ref().unwrap();
        assert_eq!(family.config.family_name.as_deref(), Some("Revised Family"));
        assert_eq!(
            workspace.font.document_source(),
            path.canonicalize().unwrap()
        );
    }

    #[test]
    fn background_save_keeps_edits_made_while_the_snapshot_is_pending() {
        use std::sync::mpsc;
        use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("runebender-bg-save-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("Fixture.ufo");
        let mut font = norad::Font::new();
        let mut glyph = norad::Glyph::new("A");
        glyph.width = 400.0;
        font.default_layer_mut().insert_glyph(glyph);
        font.save(&path).unwrap();
        let mut workspace = Workspace::open(&path).unwrap();
        let layer = workspace
            .font
            .project
            .document_sources()
            .next()
            .unwrap()
            .default_layer();
        let set_width = |workspace: &mut Workspace, width| {
            workspace
                .font
                .project
                .edit_document_layer("A", &layer, |draft| {
                    draft.set_width(width)?;
                    Ok(())
                })
                .unwrap();
            workspace.modified = true;
        };
        set_width(&mut workspace, 500.0);
        let (release, blocked) = mpsc::sync_channel(1);
        let _barrier = submit_document_job(move || {
            blocked.recv().unwrap();
            Ok(())
        })
        .unwrap();
        assert!(workspace.start_save_job(None, None));
        assert!(workspace.poll_file_job().is_none());
        set_width(&mut workspace, 600.0);
        release.send(()).unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let saved = loop {
            if let Some(saved) = workspace.poll_file_job() {
                break saved;
            }
            assert!(Instant::now() < deadline, "background save did not finish");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(
            !saved,
            "the completed write is older than the live document"
        );
        assert!(workspace.modified);
        assert_eq!(
            workspace
                .font
                .project
                .document_layer("A", &layer)
                .unwrap()
                .width(),
            600.0
        );
        assert_eq!(
            norad::Font::load(&path)
                .unwrap()
                .get_glyph("A")
                .unwrap()
                .width,
            500.0
        );
        let destination = directory.join("Copy");
        std::fs::create_dir(&destination).expect("the Save As folder is selected before saving");
        let mut snapshot = workspace.font.project.snapshot_for_worker();
        let revision = snapshot.document_revision();
        snapshot.save_as(&destination).unwrap();
        let roots = project_roots(&snapshot);
        let saved = SavedFont {
            project: snapshot,
            fingerprint: source_fingerprint(&roots),
            roots,
            directory: Some(destination.clone()),
            overwritten: false,
            error: None,
        };
        workspace.inspector.features_edited = true;
        assert!(!workspace.finish_worker_save(revision, saved));
        assert!(destination.join("Fixture.ufo").exists());
        assert_eq!(workspace.font.document_source(), path);
        assert!(workspace.inspector.features_edited);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn dropped_font_cannot_replace_an_unapplied_feature_draft() {
        let mut app = AppState::open(None);
        let workspace = app.workspace.as_mut().unwrap();
        workspace.inspector.features_edited = true;
        let id = workspace.document_id;
        assert!(!app.open_path(FsPath::new("Other.ufo")));
        let workspace = app.workspace.as_ref().unwrap();
        assert_eq!(workspace.document_id, id);
        assert!(workspace.inspector.features_edited);
    }

    fn projected_glyph(session: &Session) -> norad::Glyph {
        session
            .projected_glyph()
            .expect("an editor session has a canonical layer")
    }

    #[test]
    fn imported_babelfont_starts_unsaved() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/babelfont/Basic.babelfont");
        let workspace = Workspace::open(&path).expect("the Babelfont fixture opens");
        assert!(workspace.modified, "an imported copy needs to be saved");
        assert!(workspace.font.project.is_modified());
        assert!(!path.with_extension("ufo").exists());
    }

    #[cfg(feature = "integration-fonts")]
    fn copy_tree(source: &std::path::Path, destination: &std::path::Path) {
        std::fs::create_dir_all(destination).expect("the destination directory is created");
        for entry in std::fs::read_dir(source).expect("the source directory is readable") {
            let entry = entry.expect("the source entry is readable");
            let from = entry.path();
            let to = destination.join(entry.file_name());
            if entry
                .file_type()
                .expect("the source type is readable")
                .is_dir()
            {
                copy_tree(&from, &to);
            } else {
                std::fs::copy(&from, &to).expect("the source file is copied");
            }
        }
    }

    fn two_master_designspace(label: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "runebender-xilem-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        std::fs::create_dir_all(&dir).expect("the fixture directory is created");
        norad::Font::new()
            .save(dir.join("Regular.ufo"))
            .expect("the regular master saves");
        norad::Font::new()
            .save(dir.join("Bold.ufo"))
            .expect("the bold master saves");
        let designspace = dir.join("Test.designspace");
        std::fs::write(
            &designspace,
            r#"<?xml version='1.0' encoding='UTF-8'?>
<designspace format="4.0">
  <axes><axis name="Weight" tag="wght" minimum="400" default="400" maximum="700"/></axes>
  <sources>
    <source familyname="Test" stylename="Regular" filename="Regular.ufo">
      <location><dimension name="Weight" xvalue="400"/></location>
    </source>
    <source familyname="Test" stylename="Bold" filename="Bold.ufo">
      <location><dimension name="Weight" xvalue="700"/></location>
    </source>
  </sources>
</designspace>"#,
        )
        .expect("the designspace fixture saves");
        (dir, designspace)
    }

    #[test]
    fn source_commands_preserve_glyph_history_across_removal_and_reorder() {
        let (dir, designspace) = two_master_designspace("source-commands");
        let mut app = Workspace::open(&designspace).unwrap();
        app.filters.filter = "A".into();
        app.new_glyph();
        app.set_master(1);
        app.mode = Mode::Overview;
        app.selected = app.font.index_of("A");
        let old_width = app.font.font_snapshot().get_glyph("A").unwrap().width;
        app.overview_set_advance("750".into());
        let source = app.font.project.source_id(1).unwrap();
        let address = app.font.active_layer_address("A").unwrap();
        assert_eq!(
            app.font.project.document_layer_history_depth(
                &address,
                runebender::font::history::HistoryDirection::Undo,
            ),
            1
        );
        app.font.project.move_source(source, 0).unwrap();
        app.font.rebuild_cache();
        app.refresh_source_views();
        assert_eq!(app.font.project.source_index(source), Some(0));
        app.font.project.remove_source(source).unwrap();
        app.font.rebuild_cache();
        app.refresh_source_views();
        assert!(app.font.project.source_index(source).is_none());
        app.undo_active_edit(false);
        assert_eq!(app.font.project.source_index(source), Some(0));
        app.undo_active_edit(false);
        assert_eq!(app.font.project.source_index(source), Some(1));
        app.mode = Mode::Overview;
        app.undo_active_edit(false);
        assert_eq!(
            app.font.font_snapshot().get_glyph("A").unwrap().width,
            old_width
        );
        app.set_axis(0, 550.0);
        app.font
            .project
            .add_interpolated_source(
                "Medium",
                "Medium.ufo",
                &app.font.project.preview_location().clone(),
            )
            .unwrap();
        app.font.rebuild_cache();
        app.refresh_source_views();
        assert_eq!(app.font.master_count(), 3);
        assert_eq!(
            app.font.master_names()[app.font.active()].as_str(),
            "Medium"
        );
        assert!(app.save());
        assert!(dir.join("Medium.ufo").exists());
        let reopened = Workspace::open(&designspace).unwrap();
        assert_eq!(reopened.font.master_count(), 3);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn opens_an_empty_ufo_and_creates_its_first_glyph() {
        let path = std::env::temp_dir().join(format!(
            "runebender-xilem-empty-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        norad::Font::new()
            .save(&path)
            .expect("the empty UFO fixture saves");

        let mut workspace = Workspace::open(&path).expect("an empty UFO opens");
        let document_id = workspace.document_id;
        assert!(matches!(workspace.mode, Mode::Overview));
        for title in [
            "Global Scripts",
            "Filters",
            "Coordinates",
            "Transformations",
            "Curves",
            "Mark",
            "Path Operations",
            "Background",
            "Measure",
        ] {
            assert!(workspace.collapsed.contains(title));
        }
        for title in ["Categories", "Sidebar Spacing", "Axes", "Masters", "Glyph"] {
            assert!(!workspace.collapsed.contains(title));
        }
        assert!(workspace.font.glyphs.is_empty());
        assert_eq!(workspace.selected, None);
        assert!(workspace.tabs.is_empty());

        workspace.filters.filter = "A".into();
        workspace.new_glyph();
        assert_eq!(workspace.font.glyphs.len(), 1);
        assert_eq!(workspace.font.glyphs[0].name, "A");
        assert_eq!(workspace.session.glyph_name, "A");
        assert!(matches!(workspace.mode, Mode::Editor(0)));
        assert_eq!(workspace.tabs.len(), 1);
        assert!(!workspace.collapsed.contains("Coordinates"));
        assert!(!workspace.collapsed.contains("Curves"));
        for key in ["Proof", "Editor Glyph", "Editor Layers", "Editor Axes"] {
            assert!(workspace.collapsed.contains(key));
        }

        workspace.save();
        workspace.list = true;
        workspace.detail = true;
        workspace.left_collapsed = true;
        workspace.right_collapsed = true;
        workspace.filters.search_mode = 2;
        workspace.filters.search_case = true;
        workspace.filters.search_regex = true;
        workspace.filters.filter = "A".into();
        workspace.rebuild_search_regex();
        workspace.revert_to_saved();
        assert_ne!(workspace.document_id, document_id);
        assert!(workspace.list);
        assert!(workspace.detail);
        assert!(workspace.left_collapsed);
        assert!(workspace.right_collapsed);
        assert_eq!(workspace.filters.search_mode, 2);
        assert!(workspace.filters.search_case);
        assert!(workspace.filters.search_regex);
        assert!(workspace.filters.search_re.is_some());

        std::fs::remove_dir_all(path).expect("the empty UFO fixture is removed");
    }

    #[test]
    fn grid_modifiers_preserve_the_primary_and_extend_the_selection() {
        let path = std::env::temp_dir().join(format!(
            "runebender-xilem-grid-selection-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        norad::Font::new()
            .save(&path)
            .expect("the empty UFO fixture saves");
        let mut workspace = Workspace::open(&path).expect("the fixture opens");
        for name in ["A", "B", "C"] {
            workspace.mode = Mode::Overview;
            workspace.filters.filter = name.into();
            workspace.new_glyph();
        }
        workspace.mode = Mode::Overview;
        workspace.filters.filter.clear();

        workspace.grid_select(0, false, false);
        workspace.grid_select(2, true, false);
        assert_eq!(workspace.selected, Some(2));
        assert_eq!(
            *workspace.multi_selected,
            std::collections::HashSet::from([0, 2])
        );

        workspace.grid_select(1, false, true);
        assert_eq!(workspace.selected, Some(1));
        assert_eq!(
            *workspace.multi_selected,
            std::collections::HashSet::from([0, 1, 2]),
            "shift-click extends rather than discards an existing multi-selection"
        );

        std::fs::remove_dir_all(path).expect("the fixture is removed");
    }

    #[cfg(feature = "integration-fonts")]
    #[test]
    fn disposable_virtua_edit_undo_save_reopen_preserves_unrelated_data() {
        let source = crate::integration_fonts::dir();
        let root = std::env::temp_dir().join(format!(
            "runebender-xilem-virtua-trial-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        let copied = root.join("sources");
        copy_tree(&source, &copied);
        let designspace = copied.join("VirtuaGrotesk.designspace");
        let designspace_before = std::fs::read(&designspace).expect("the designspace is readable");

        let mut workspace =
            Workspace::open(&designspace).expect("the disposable designspace opens");
        assert_eq!(workspace.font.master_count(), 2);
        assert_eq!(workspace.font.master_name(0), "Regular");
        assert_eq!(workspace.font.master_name(1), "Bold");
        let arabic = runebender::ui::sidebar::language_groups()
            .iter()
            .position(|group| group.label == "Arabic")
            .expect("the Arabic script filter exists");
        assert!(workspace.language_count(arabic) >= 300);
        workspace.filters.sel = Sel::Language(arabic);
        let arabic_cells = workspace.filtered_cells();
        assert!(
            arabic_cells
                .iter()
                .any(|cell| cell.name.as_ref() == "beh-ar")
        );
        assert!(
            arabic_cells
                .iter()
                .any(|cell| cell.name.as_ref() == "beh-ar.init")
        );
        assert!(!arabic_cells.iter().any(|cell| cell.name.as_ref() == "R"));
        workspace.filters.sel = Sel::Category(GlyphCategory::All);

        for (name, unicode) in [
            ("R", Some('R')),
            ("beh-ar", Some('\u{0628}')),
            ("kasra-ar", Some('\u{0650}')),
            ("lam_alef-ar", None),
        ] {
            workspace.filters.filter = name.into();
            let cells = workspace.filtered_cells();
            assert!(cells.iter().any(|cell| cell.name.as_ref() == name));
            let index = workspace.font.index_of(name).expect("the glyph is indexed");
            let source_glyph = workspace
                .font
                .font_snapshot()
                .get_glyph(name)
                .expect("the source glyph exists")
                .clone();
            workspace.open_glyph(index);
            assert_eq!(projected_glyph(&workspace.session), source_glyph);
            assert_eq!(workspace.inspector.name_buf, name);
            assert_eq!(
                workspace.inspector.unicode_buf,
                unicode
                    .map(|character| format!("{:04X}", character as u32))
                    .unwrap_or_default()
            );
            assert_eq!(workspace.session.advance(), source_glyph.width);
        }
        workspace.filters.filter.clear();
        workspace.set_master(1);
        assert_eq!(workspace.font.master_name(workspace.font.active()), "Bold");
        assert_eq!(workspace.session.glyph_name, "lam_alef-ar");
        workspace.set_master(0);
        assert_eq!(
            workspace.font.master_name(workspace.font.active()),
            "Regular"
        );

        let index = workspace.font.index_of("R").expect("Virtua contains R");
        workspace.open_glyph(index);
        let original_x = projected_glyph(&workspace.session).contours[0].points[0].x;
        let original_width = workspace.session.advance();
        let original_anchor_count = workspace.session.anchor_points().len();

        workspace.apply_op(|session| {
            session
                .selection
                .insert(session.point_id_at(0, 0).expect("first glyph point"));
            session.nudge(2.0, 0.0)
        });
        workspace.set_advance_from_buf(format!("{}", original_width + 4.0));
        workspace.apply_op(|session| {
            session.add_anchor(123.0, 456.0);
            true
        });
        assert!(workspace.modified);

        for _ in 0..3 {
            workspace.undo_active_edit(false);
        }
        assert_eq!(
            projected_glyph(&workspace.session).contours[0].points[0].x,
            original_x
        );
        assert_eq!(workspace.session.advance(), original_width);
        assert_eq!(
            workspace.session.anchor_points().len(),
            original_anchor_count
        );
        for _ in 0..3 {
            workspace.undo_active_edit(true);
        }
        assert_eq!(
            projected_glyph(&workspace.session).contours[0].points[0].x,
            original_x + 2.0
        );
        assert_eq!(workspace.session.advance(), original_width + 4.0);
        assert_eq!(
            workspace.session.anchor_points().len(),
            original_anchor_count + 1
        );

        // Anchor edits can realign dependent composites.
        // Save/reopen must preserve the complete post-edit document, including those changes.
        let expected_fonts: Vec<norad::Font> = workspace
            .font
            .project
            .document_sources()
            .map(|source| {
                workspace
                    .font
                    .project
                    .encode_ufo_source(source.id())
                    .unwrap()
            })
            .collect();

        assert!(workspace.save());
        assert!(!workspace.modified);
        assert_eq!(
            std::fs::read(&designspace).expect("the designspace remains readable"),
            designspace_before,
            "saving masters must not rewrite their relative designspace paths"
        );

        let reopened = Workspace::open(&designspace).expect("the saved designspace reopens");
        let reopened_font = reopened.font.font_snapshot();
        let reopened_r = reopened_font.get_glyph("R").expect("R survives reopening");
        assert_eq!(reopened_r.contours[0].points[0].x, original_x + 2.0);
        assert_eq!(reopened_r.width, original_width + 4.0);
        assert_eq!(reopened_r.anchors.len(), original_anchor_count + 1);

        for (master_index, expected) in expected_fonts.into_iter().enumerate() {
            let source = reopened.font.project.source_id(master_index).unwrap();
            let actual = reopened.font.project.encode_ufo_source(source).unwrap();
            assert_eq!(
                actual, expected,
                "save/reopen preserves every edited and unrelated glyph"
            );
        }

        std::fs::remove_dir_all(root).expect("the disposable Virtua copy is removed");
    }

    #[test]
    fn reload_keeps_open_tabs_and_their_viewports() {
        let path = std::env::temp_dir().join(format!(
            "runebender-xilem-tabs-reload-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        norad::Font::new()
            .save(&path)
            .expect("the empty UFO fixture saves");
        let mut workspace = Workspace::open(&path).expect("the fixture opens");
        workspace.filters.filter = "A".into();
        workspace.new_glyph();
        workspace.new_tab();
        workspace.filters.filter = "B".into();
        workspace.new_glyph();
        let mut session = (*workspace.session).clone();
        session.viewport.offset = kurbo::Vec2::new(40.0, 50.0);
        session.viewport.zoom = 2.0;
        workspace.session = Arc::new(session);
        workspace.set_editor_text("B beside beh \u{0628}".into());
        workspace.preview.preview_text = "B preview \u{0628}".into();
        workspace.preview.preview_visible = false;
        workspace.text_dir = Some(runebender::text::buffer::TextDirection::RightToLeft);
        workspace
            .text_feature_overrides
            .insert("rlig".into(), false);
        workspace.text_script = Some("arab".into());
        workspace.text_language = Some("ur".into());
        workspace.park();
        workspace.activate_tab(0);
        let mut session = (*workspace.session).clone();
        session.viewport.offset = kurbo::Vec2::new(10.0, 20.0);
        session.viewport.zoom = 1.5;
        workspace.session = Arc::new(session);
        workspace.park();
        workspace.activate_tab(1);
        workspace.save();

        workspace.reload_from_disk();

        assert_eq!(workspace.tabs.len(), 2);
        assert_eq!(workspace.tabs[0].session.glyph_name, "A");
        assert_eq!(workspace.tabs[1].session.glyph_name, "B");
        assert_eq!(workspace.active_tab, 1);
        assert_eq!(workspace.session.glyph_name, "B");
        assert_eq!(workspace.tabs[0].session.viewport.offset.x, 10.0);
        assert_eq!(workspace.tabs[0].session.viewport.offset.y, 20.0);
        assert_eq!(workspace.tabs[0].session.viewport.zoom, 1.5);
        assert_eq!(workspace.session.viewport.offset.x, 40.0);
        assert_eq!(workspace.session.viewport.offset.y, 50.0);
        assert_eq!(workspace.session.viewport.zoom, 2.0);
        assert_eq!(workspace.initial_text, "B beside beh \u{0628}");
        assert_eq!(workspace.preview.preview_text, "B preview \u{0628}");
        assert!(!workspace.preview.preview_visible);
        assert_eq!(
            workspace.text_dir,
            Some(runebender::text::buffer::TextDirection::RightToLeft)
        );
        assert_eq!(workspace.text_feature_overrides.get("rlig"), Some(&false));
        assert_eq!(workspace.text_script.as_deref(), Some("arab"));
        assert_eq!(workspace.text_language.as_deref(), Some("ur"));

        std::fs::remove_dir_all(path).expect("the empty UFO fixture is removed");
    }

    #[test]
    fn navigation_stays_clean_and_external_reload_never_overwrites_unsaved_work() {
        let path = std::env::temp_dir().join(format!(
            "runebender-xilem-external-reload-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        let mut font = norad::Font::new();
        font.default_layer_mut()
            .insert_glyph(norad::Glyph::new("A"));
        font.save(&path).expect("the fixture saves");

        let mut workspace = Workspace::open(&path).expect("the fixture opens");
        let index = workspace.font.index_of("A").expect("A exists");
        workspace.open_glyph(index);
        workspace.back_to_overview();
        assert!(!workspace.modified, "navigation alone is not an edit");

        workspace.open_glyph(index);
        workspace.set_advance_from_buf("604".into());
        assert!(workspace.modified);
        let unsaved_width = workspace.session.advance();

        let mut external = norad::Font::load(&path).expect("the fixture reloads externally");
        external
            .default_layer_mut()
            .get_glyph_mut("A")
            .expect("external A exists")
            .width = 712.0;
        external.save(&path).expect("the external change saves");
        workspace.reload_from_disk();

        assert_eq!(workspace.session.advance(), unsaved_width);
        assert_eq!(
            workspace.note,
            "sources changed on disk; Save As preserves your edits, or Revert to Saved accepts disk changes"
        );
        assert!(workspace.modified);
        assert!(!workspace.save_with_conflict(|| SaveConflict::Cancel));
        assert!(workspace.modified);
        assert_eq!(
            norad::Font::load(&path)
                .unwrap()
                .get_glyph("A")
                .unwrap()
                .width,
            712.0
        );
        assert!(workspace.save_with_conflict(|| SaveConflict::Overwrite));
        assert!(
            workspace.note.ends_with("over changes made on disk"),
            "{}",
            workspace.note
        );
        let written = norad::Font::load(&path).expect("the source remains readable");
        assert_eq!(written.get_glyph("A").unwrap().width, unsaved_width);

        // an external change after that is taken by Revert to Saved
        let mut external = norad::Font::load(&path).expect("the saved source loads");
        external
            .default_layer_mut()
            .get_glyph_mut("A")
            .expect("A exists")
            .width = 712.0;
        external.save(&path).expect("the external change saves");
        workspace.revert_to_saved();
        assert_eq!(workspace.session.advance(), 712.0);
        assert!(!workspace.modified);

        std::fs::remove_dir_all(path).expect("the fixture is removed");
    }

    #[test]
    fn external_feature_include_changes_block_overwriting_save() {
        let directory = std::env::temp_dir().join(format!(
            "runebender-xilem-feature-watch-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        let source = directory.join("Source.ufo");
        std::fs::create_dir(&directory).expect("the fixture directory is created");
        let mut font = norad::Font::new();
        font.features = "include(shared.fea);".into();
        font.save(&source).expect("the source fixture saves");
        let dependency = source.join("shared.fea");
        std::fs::write(&dependency, "# original dependency\n")
            .expect("the dependency fixture saves");
        let mut workspace = Workspace::open(&source).expect("the source fixture opens");
        workspace.filters.filter = "A".into();
        workspace.new_glyph();
        assert!(workspace.modified);

        std::fs::write(&dependency, "# external replacement\n")
            .expect("the dependency changes externally");

        assert!(!workspace.save_with_conflict(|| SaveConflict::Cancel));
        assert!(workspace.modified);
        assert!(norad::Font::load(&source).unwrap().get_glyph("A").is_none());
        assert_eq!(
            std::fs::read_to_string(&dependency).unwrap(),
            "# external replacement\n"
        );
        std::fs::remove_dir_all(directory).expect("the fixture directory is removed");
    }

    #[test]
    fn a_save_event_does_not_reload_away_undo_history() {
        let path = std::env::temp_dir().join(format!(
            "runebender-xilem-own-save-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        let mut font = norad::Font::new();
        let mut glyph = norad::Glyph::new("A");
        glyph.width = 500.0;
        font.default_layer_mut().insert_glyph(glyph);
        font.save(&path).expect("the fixture saves");

        let mut workspace = Workspace::open(&path).expect("the fixture opens");
        workspace.open_glyph(0);
        workspace.set_advance_from_buf("620".into());
        let address = workspace
            .font
            .active_layer_address("A")
            .expect("A has an active canonical layer");
        assert!(workspace.save());
        assert_eq!(
            workspace.note,
            format!("Saved {}", path.file_name().unwrap().to_string_lossy())
        );
        assert!(workspace.font.project.can_replay_document_layer_history(
            &address,
            runebender::font::history::HistoryDirection::Undo,
        ));
        workspace.reload_from_disk();
        assert_eq!(workspace.session.advance(), 620.0);
        assert!(workspace.font.project.can_replay_document_layer_history(
            &address,
            runebender::font::history::HistoryDirection::Undo,
        ));
        workspace.undo_active_edit(false);
        assert_eq!(workspace.session.advance(), 500.0);
        workspace.revert_to_saved();
        assert_eq!(workspace.session.advance(), 620.0);
        assert!(!workspace.modified);
        std::fs::remove_dir_all(path).expect("the fixture is removed");
    }

    #[test]
    fn glyph_metadata_validates_undoes_and_survives_save_reopen() {
        let path = std::env::temp_dir().join(format!(
            "runebender-xilem-metadata-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        let mut font = norad::Font::new();
        let mut glyph = norad::Glyph::new("A");
        glyph.width = 500.0;
        let mut contour = norad::Contour::default();
        for (x, y) in [(50.0, 0.0), (450.0, 0.0), (450.0, 700.0), (50.0, 700.0)] {
            contour.points.push(norad::ContourPoint::new(
                x,
                y,
                norad::PointType::Line,
                false,
                None,
                None,
            ));
        }
        glyph.contours.push(contour);
        font.default_layer_mut().insert_glyph(glyph);
        font.default_layer_mut()
            .insert_glyph(norad::Glyph::new("B"));
        font.save(&path).expect("the metadata fixture saves");

        let mut workspace = Workspace::open(&path).expect("the metadata fixture opens");
        let index = workspace.font.index_of("A").expect("A exists");
        workspace.open_glyph(index);
        let original = projected_glyph(&workspace.session);

        workspace.set_advance_from_buf("NaN".into());
        workspace.set_lsb_from_buf("inf".into());
        workspace.set_rsb_from_buf("-inf".into());
        workspace.set_unicode_from_buf("not hex".into());
        workspace.inspector.name_buf = "B".into();
        workspace.commit_rename();
        assert_eq!(projected_glyph(&workspace.session), original);
        assert!(!workspace.modified, "invalid fields do not dirty the font");
        assert_eq!(workspace.inspector.name_buf, "A");
        assert_eq!(workspace.note, "Cannot rename A to B");

        workspace.set_unicode_from_buf("U+0628".into());
        assert_eq!(workspace.session.codepoint(), Some('\u{0628}'));
        workspace.undo_active_edit(false);
        assert_eq!(workspace.session.codepoint(), None);
        workspace.undo_active_edit(true);
        assert_eq!(workspace.session.codepoint(), Some('\u{0628}'));

        workspace.set_mark(Some("blue".into()));
        let marked = projected_glyph(&workspace.session);
        assert_eq!(
            marked
                .lib
                .get(runebender::font::model::glyph_metadata::MARK_LABEL_KEY),
            Some(&plist::Value::String("blue".into()))
        );
        assert!(
            marked
                .lib
                .contains_key(runebender::font::model::glyph_metadata::MARK_COLOR_KEY)
        );
        workspace.undo_active_edit(false);
        let unmarked = projected_glyph(&workspace.session);
        assert!(
            !unmarked
                .lib
                .contains_key(runebender::font::model::glyph_metadata::MARK_LABEL_KEY)
        );
        workspace.undo_active_edit(true);

        workspace.set_advance_from_buf("620".into());
        assert_eq!(workspace.session.advance(), 620.0);
        workspace.undo_active_edit(false);
        assert_eq!(workspace.session.advance(), 500.0);
        workspace.undo_active_edit(true);
        assert_eq!(workspace.session.advance(), 620.0);

        let before = workspace.session.side_bearings().expect("A has ink");
        workspace.set_lsb_from_buf("80".into());
        let shifted = workspace
            .session
            .side_bearings()
            .expect("shifted A has ink");
        assert_eq!(shifted.lsb, 80);
        assert_eq!(
            shifted.advance, before.advance,
            "LSB keeps the advance fixed"
        );
        assert_eq!(shifted.rsb, before.rsb - 30);
        workspace.undo_active_edit(false);
        let restored = workspace
            .session
            .side_bearings()
            .expect("restored A has ink");
        assert_eq!(restored.lsb, before.lsb);
        assert_eq!(restored.rsb, before.rsb);
        assert_eq!(restored.advance, before.advance);

        workspace.set_rsb_from_buf("200".into());
        assert_eq!(
            workspace.session.side_bearings().expect("A has ink").rsb,
            200
        );
        workspace.inspector.name_buf = "A.alt".into();
        workspace.commit_rename();
        assert_eq!(workspace.session.glyph_name, "A.alt");
        assert_eq!(workspace.note, "Renamed A to A.alt");
        workspace.undo_active_edit(false);
        assert_eq!(workspace.session.glyph_name, "A");
        assert_eq!(workspace.note, "Undid rename to A");
        workspace.undo_active_edit(false);
        assert_eq!(
            workspace.session.advance(),
            620.0,
            "the older RSB edit follows the rename"
        );
        workspace.undo_active_edit(true);
        assert_eq!(workspace.session.advance(), 650.0);
        workspace.undo_active_edit(true);
        assert_eq!(workspace.session.glyph_name, "A.alt");
        assert_eq!(workspace.note, "Redid rename to A.alt");
        assert!(workspace.modified);
        assert!(workspace.save());

        let reopened = Workspace::open(&path).expect("the saved metadata fixture reopens");
        let reopened_font = reopened.font.font_snapshot();
        assert!(reopened_font.get_glyph("A").is_none());
        let glyph = reopened_font
            .get_glyph("A.alt")
            .expect("the renamed glyph survives reopening");
        assert_eq!(glyph.width, 650.0);
        assert_eq!(glyph.codepoints.iter().collect::<Vec<_>>(), ['\u{0628}']);
        assert_eq!(
            glyph
                .lib
                .get(runebender::font::model::glyph_metadata::MARK_LABEL_KEY),
            Some(&plist::Value::String("blue".into()))
        );
        std::fs::remove_dir_all(path).expect("the metadata fixture is removed");
    }

    #[test]
    fn unicode_and_rename_undo_atomically_across_masters() {
        let (dir, designspace) = two_master_designspace("metadata-masters");
        for source in [dir.join("Regular.ufo"), dir.join("Bold.ufo")] {
            let mut font = norad::Font::load(&source).expect("the master reloads");
            let mut glyph = norad::Glyph::new("A");
            glyph.width = 500.0;
            font.default_layer_mut().insert_glyph(glyph);
            font.save(&source).expect("the master with A saves");
        }
        let mut workspace = Workspace::open(&designspace).expect("the designspace opens");
        let index = workspace.font.index_of("A").expect("A exists");
        workspace.open_glyph(index);

        workspace.set_unicode_from_buf("U+0628".into());
        assert_eq!(
            workspace.font.project.document_glyph_codepoints("A"),
            Some(vec![vec!['\u{0628}']; 2])
        );
        workspace.undo_active_edit(false);
        assert_eq!(
            workspace.font.project.document_glyph_codepoints("A"),
            Some(vec![Vec::new(), Vec::new()])
        );
        workspace.undo_active_edit(true);
        assert_eq!(
            workspace.font.project.document_glyph_codepoints("A"),
            Some(vec![vec!['\u{0628}']; 2])
        );

        workspace.inspector.name_buf = "beh.test".into();
        workspace.commit_rename();
        assert!(workspace.font.project.document_glyph("beh.test").is_some());
        workspace.undo_active_edit(false);
        assert!(workspace.font.project.document_glyph("A").is_some());
        workspace.undo_active_edit(true);
        assert!(workspace.font.project.document_glyph("beh.test").is_some());

        workspace.back_to_overview();
        workspace.overview_set_unicode("0041".into());
        assert_eq!(
            workspace.font.project.document_glyph_codepoints("beh.test"),
            Some(vec![vec!['A']; 2])
        );
        workspace.undo_active_edit(false);
        assert_eq!(
            workspace.font.project.document_glyph_codepoints("beh.test"),
            Some(vec![vec!['\u{0628}']; 2])
        );
        workspace.undo_active_edit(true);
        workspace.overview_set_advance("700".into());
        assert_eq!(
            workspace
                .font
                .font_snapshot()
                .get_glyph("beh.test")
                .unwrap()
                .width,
            700.0
        );
        workspace.undo_active_edit(false);
        assert_eq!(
            workspace
                .font
                .font_snapshot()
                .get_glyph("beh.test")
                .unwrap()
                .width,
            500.0
        );
        workspace.undo_active_edit(true);
        assert_eq!(
            workspace
                .font
                .font_snapshot()
                .get_glyph("beh.test")
                .unwrap()
                .width,
            700.0
        );

        assert!(workspace.save());
        let reopened = Workspace::open(&designspace).expect("saved masters reopen");
        for source in reopened.font.project.document_sources() {
            let snapshot = reopened
                .font
                .project
                .encode_ufo_source(source.id())
                .unwrap();
            let glyph = snapshot.get_glyph("beh.test").expect("rename persisted");
            assert!(glyph.codepoints.contains('A'));
        }
        std::fs::remove_dir_all(dir).expect("the fixture is removed");
    }

    #[test]
    fn reload_keeps_the_active_master_of_a_designspace() {
        let (dir, designspace) = two_master_designspace("designspace-reload");
        let mut workspace = Workspace::open(&designspace).expect("the designspace opens");
        assert_eq!(workspace.font.master_names().len(), 2);
        workspace.set_master(1);

        workspace.reload_from_disk();

        assert_eq!(workspace.font.master_names().len(), 2);
        assert_eq!(workspace.font.active(), 1);
        assert_eq!(workspace.font.master_name(1), "Bold");
        std::fs::remove_dir_all(dir).expect("the designspace fixture is removed");
    }

    #[test]
    fn overview_axes_preview_and_return_to_the_editable_master() {
        use kurbo::Shape as _;
        let (dir, designspace) = two_master_designspace("overview-axis");
        for (file, width) in [("Regular.ufo", 100.0), ("Bold.ufo", 300.0)] {
            let mut font = norad::Font::new();
            let mut glyph = norad::Glyph::new("A");
            glyph.codepoints.set(['A']);
            glyph.width = 500.0;
            glyph.contours.push(norad::Contour::new(
                [(0.0, 0.0), (width, 0.0), (width, 400.0), (0.0, 400.0)]
                    .into_iter()
                    .map(|(x, y)| {
                        norad::ContourPoint::new(x, y, norad::PointType::Line, false, None, None)
                    })
                    .collect(),
                None,
            ));
            font.default_layer_mut().insert_glyph(glyph);
            font.save(dir.join(file)).unwrap();
        }
        let mut app = Workspace::open(&designspace).unwrap();
        let i = app.font.index_of("A").unwrap();
        app.set_axis(0, 550.0);
        assert_eq!(app.cells[i].outline.bounding_box().width(), 200.0);
        app.set_master(0);
        assert!(app.on_active_master());
        assert_eq!(app.cells[i].outline.bounding_box().width(), 100.0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn off_master_status_distinguishes_incompatible_glyphs() {
        let (dir, designspace) = two_master_designspace("incompatible-axis-status");
        let mut workspace = Workspace::open(&designspace).expect("the designspace opens");
        workspace.filters.filter = "A".into();
        workspace.new_glyph();
        workspace.set_axis(0, 550.0);
        assert_eq!(
            workspace.interpolation_status().as_deref(),
            Some("interpolated")
        );

        let source = workspace
            .font
            .project
            .source_id(1)
            .expect("the second source exists");
        let layer = workspace
            .font
            .project
            .document_source(source)
            .expect("the second source is canonical")
            .default_layer();
        workspace
            .font
            .project
            .edit_document_layer("A", &layer, |draft| {
                draft.add_shape_contour(kurbo::Rect::new(10.0, 20.0, 11.0, 21.0), false)?;
                Ok(())
            })
            .expect("the second source outline changes");
        workspace.font.project.recheck_compat("A");

        let status = workspace
            .interpolation_status()
            .expect("the off-master location has a status");
        assert!(status.starts_with("Cannot interpolate:"));
        assert!(status.contains("Regular 0c"));
        assert!(status.contains("Bold 1c"));
        assert!(workspace.interp_preview().is_none());

        std::fs::remove_dir_all(dir).expect("the designspace fixture is removed");
    }

    #[test]
    fn save_as_retargets_and_reopens_a_complete_designspace_copy() {
        let (dir, designspace) = two_master_designspace("designspace-save-as");
        let original_designspace = std::fs::read(&designspace).expect("the source is readable");
        for ufo in ["Regular.ufo", "Bold.ufo"] {
            let source = dir.join(ufo);
            let mut font = norad::Font::load(&source).expect("the source UFO loads");
            font.features = "include(../shared.fea);".into();
            let layer = font
                .layers
                .new_layer("Sketch")
                .expect("the test layer is new");
            let mut glyph = norad::Glyph::new("guide");
            glyph.width = 321.0;
            layer.insert_glyph(glyph);
            font.font_info.note = Some("save-as metadata".into());
            font.save(&source).expect("the source features save");
            std::fs::write(
                source.join("lib.plist"),
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>com.runebender.roundtrip</key><string>kept</string></dict></plist>"#,
            )
            .expect("the fixture lib is written");
        }
        std::fs::write(dir.join("shared.fea"), "# shared Save As include\n")
            .expect("the shared feature include is written");
        let mut workspace = Workspace::open(&designspace).expect("the designspace opens");

        let copy = dir.join("copy");
        std::fs::create_dir(&copy).expect("the copy directory is created");
        assert!(workspace.save_as_to(&copy));
        let copied_designspace = copy.join("Test.designspace");
        assert_eq!(workspace.font.document_source(), copied_designspace);
        assert_eq!(
            std::fs::read(&designspace).expect("the original remains readable"),
            original_designspace,
            "Save As must not rewrite the original designspace"
        );

        let copied_doc = norad::designspace::DesignSpaceDocument::load(&copied_designspace)
            .expect("the copied designspace loads");
        assert_eq!(
            copied_doc
                .sources
                .iter()
                .map(|source| source.filename.as_str())
                .collect::<Vec<_>>(),
            ["Regular.ufo", "Bold.ufo"]
        );
        assert!(copied_doc.sources.iter().all(|source| {
            !std::path::Path::new(&source.filename).is_absolute()
                && copy.join(&source.filename).exists()
        }));
        assert_eq!(
            std::fs::read_to_string(copy.join("shared.fea")).unwrap(),
            "# shared Save As include\n"
        );

        let reopened = Workspace::open(&copied_designspace).expect("the copied project reopens");
        assert_eq!(reopened.font.master_names(), ["Regular", "Bold"]);
        assert_eq!(reopened.font.feature_text(), "include(../shared.fea);");
        for source in reopened.font.project.document_sources() {
            let snapshot = reopened
                .font
                .project
                .encode_ufo_source(source.id())
                .unwrap();
            assert_eq!(
                snapshot
                    .lib
                    .get("com.runebender.roundtrip")
                    .and_then(|v| v.as_string()),
                Some("kept")
            );
            assert_eq!(snapshot.font_info.note.as_deref(), Some("save-as metadata"));
            assert_eq!(
                snapshot
                    .layers
                    .get("Sketch")
                    .and_then(|layer| layer.get_glyph("guide"))
                    .map(|glyph| glyph.width),
                Some(321.0)
            );
        }

        assert!(
            !workspace.save_as_to(&copy),
            "an existing destination is never overwritten"
        );
        std::fs::remove_dir_all(dir).expect("the fixture is removed");
    }

    #[test]
    fn save_as_retargets_and_reopens_a_single_ufo_copy() {
        let dir = std::env::temp_dir().join(format!(
            "runebender-xilem-ufo-save-as-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        std::fs::create_dir(&dir).expect("the fixture directory is created");
        let original = dir.join("Source.ufo");
        let mut font = norad::Font::new();
        font.features = "include(includes/shared.fea);".into();
        font.save(&original).expect("the original UFO saves");
        std::fs::create_dir(original.join("includes")).unwrap();
        std::fs::write(
            original.join("includes/shared.fea"),
            "# shared Save As include\n",
        )
        .expect("the shared feature include is written");
        let mut workspace = Workspace::open(&original).expect("the original UFO opens");
        workspace.filters.filter = "A".into();
        workspace.new_glyph();
        workspace.set_advance_from_buf("543".into());

        let copy = dir.join("copy");
        std::fs::create_dir(&copy).expect("the copy directory is created");
        assert!(workspace.save_as_to(&copy));
        let target = copy.join("Source.ufo");
        assert_eq!(workspace.font.document_source(), target);
        assert!(
            norad::Font::load(&original)
                .expect("the original remains readable")
                .get_glyph("A")
                .is_none(),
            "Save As must not modify the original UFO"
        );
        let reopened = Workspace::open(&target).expect("the copied UFO reopens");
        assert_eq!(
            reopened.font.font_snapshot().get_glyph("A").unwrap().width,
            543.0
        );
        assert_eq!(
            reopened.font.feature_text(),
            "include(includes/shared.fea);"
        );
        assert_eq!(
            std::fs::read_to_string(target.join("includes/shared.fea")).unwrap(),
            "# shared Save As include\n"
        );

        std::fs::remove_dir_all(dir).expect("the fixture is removed");
    }

    #[test]
    fn feature_draft_blocks_master_switch_reload_and_save() {
        let (dir, designspace) = two_master_designspace("feature-draft-safety");
        let mut workspace = Workspace::open(&designspace).expect("the designspace opens");
        let original = workspace.inspector.features_buf.clone();
        workspace.edit_features(format!("{original}\n# pending review\n"));

        workspace.set_master(1);
        assert_eq!(workspace.font.active(), 0);
        assert!(workspace.note.contains("Apply or Revert"));
        workspace.reload_from_disk();
        assert!(
            workspace
                .inspector
                .features_buf
                .ends_with("# pending review\n")
        );
        assert!(workspace.note.contains("Apply or Revert"));
        assert!(!workspace.save());
        assert!(workspace.note.contains("Apply or Revert"));

        workspace.revert_features();
        workspace.set_master(1);
        assert_eq!(workspace.font.active(), 1);
        assert_eq!(
            workspace.inspector.features_buf,
            workspace.font.feature_text()
        );
        std::fs::remove_dir_all(dir).expect("the designspace fixture is removed");
    }

    #[test]
    fn master_switch_rebuilds_all_tabs_and_keeps_undo_on_its_origin() {
        let (dir, designspace) = two_master_designspace("master-tab-undo");
        for (file, widths) in [
            ("Regular.ufo", [500.0, 600.0]),
            ("Bold.ufo", [700.0, 800.0]),
        ] {
            let path = dir.join(file);
            let mut font = norad::Font::load(&path).expect("the fixture master loads");
            for (name, width) in ["A", "B"].into_iter().zip(widths) {
                let mut glyph = norad::Glyph::new(name);
                glyph.width = width;
                font.default_layer_mut().insert_glyph(glyph);
            }
            font.save(&path)
                .expect("the populated fixture master saves");
        }

        let mut workspace = Workspace::open(&designspace).expect("the designspace opens");
        let a = workspace.font.index_of("A").unwrap();
        workspace.open_glyph(a);
        workspace.set_advance_from_buf("510".into());
        workspace.new_tab();
        let b = workspace.font.index_of("B").unwrap();
        workspace.open_glyph(b);
        workspace.set_advance_from_buf("610".into());
        let a_tab = workspace
            .tabs
            .iter()
            .position(|tab| tab.session.glyph_name == "A")
            .unwrap();
        workspace.activate_tab(a_tab);
        assert_eq!(workspace.session.advance(), 510.0);

        workspace.set_master(1);
        assert_eq!(workspace.session.glyph_name, "A");
        assert_eq!(workspace.session.advance(), 700.0);
        let b_tab = workspace
            .tabs
            .iter()
            .position(|tab| tab.session.glyph_name == "B")
            .unwrap();
        workspace.activate_tab(b_tab);
        assert_eq!(workspace.session.advance(), 800.0);
        workspace.set_advance_from_buf("820".into());
        workspace.undo_active_edit(false);
        assert_eq!(workspace.session.advance(), 800.0);

        workspace.set_master(0);
        assert_eq!(workspace.session.glyph_name, "B");
        assert_eq!(workspace.session.advance(), 610.0);
        workspace.undo_active_edit(false);
        assert_eq!(workspace.session.advance(), 600.0);
        workspace.set_master(1);
        assert_eq!(workspace.session.advance(), 800.0);

        workspace.set_master(0);
        let a_tab = workspace
            .tabs
            .iter()
            .position(|tab| tab.session.glyph_name == "A")
            .unwrap();
        workspace.activate_tab(a_tab);
        assert_eq!(workspace.session.advance(), 510.0);
        workspace.undo_active_edit(false);
        assert_eq!(workspace.session.advance(), 500.0);
        std::fs::remove_dir_all(dir).expect("the designspace fixture is removed");
    }

    #[test]
    fn missing_active_glyph_never_parks_an_old_master_session() {
        let (dir, designspace) = two_master_designspace("master-missing-active");
        for (file, glyphs) in [
            ("Regular.ufo", [("A", 500.0), ("B", 600.0)]),
            ("Bold.ufo", [("B", 800.0), ("C", 900.0)]),
        ] {
            let path = dir.join(file);
            let mut font = norad::Font::load(&path).expect("the fixture master loads");
            for (name, width) in glyphs {
                let mut glyph = norad::Glyph::new(name);
                glyph.width = width;
                font.default_layer_mut().insert_glyph(glyph);
            }
            font.save(&path).expect("the fixture master saves");
        }

        let mut workspace = Workspace::open(&designspace).expect("the designspace opens");
        workspace.open_glyph(workspace.font.index_of("A").unwrap());
        workspace.new_tab();
        workspace.open_glyph(workspace.font.index_of("B").unwrap());
        workspace.activate_tab(0);
        assert_eq!(workspace.session.glyph_name, "A");

        workspace.set_master(1);
        assert!(matches!(workspace.mode, Mode::Overview));
        assert_eq!(workspace.tabs.len(), 1);
        assert_eq!(workspace.tabs[0].session.glyph_name, "B");
        assert_eq!(workspace.tabs[0].session.advance(), 800.0);
        assert_eq!(workspace.session.glyph_name, "B");
        assert_eq!(workspace.session.advance(), 800.0);

        workspace.set_master(0);
        assert_eq!(workspace.tabs.len(), 1);
        assert_eq!(workspace.tabs[0].session.glyph_name, "B");
        assert_eq!(workspace.tabs[0].session.advance(), 600.0);
        workspace.activate_tab(0);
        assert!(matches!(workspace.mode, Mode::Editor(_)));
        assert_eq!(workspace.session.glyph_name, "B");
        assert_eq!(workspace.session.advance(), 600.0);

        std::fs::remove_dir_all(dir).expect("the fixture is removed");
    }

    #[test]
    fn save_reopen_keeps_a_new_glyph_in_every_master() {
        let (dir, designspace) = two_master_designspace("designspace-save");
        let mut workspace = Workspace::open(&designspace).expect("the designspace opens");
        workspace.filters.filter = "A".into();
        workspace.new_glyph();
        assert!(workspace.modified);
        assert!(workspace.save());

        let mut reopened = Workspace::open(&designspace).expect("the saved designspace reopens");
        assert!(reopened.font.index_of("A").is_some());
        reopened.set_master(1);
        assert!(reopened.font.index_of("A").is_some());
        std::fs::remove_dir_all(dir).expect("the designspace fixture is removed");
    }

    #[test]
    fn component_add_move_undo_and_save_reopen() {
        let path = std::env::temp_dir().join(format!(
            "runebender-xilem-components-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        let mut font = norad::Font::new();
        let mut base = norad::Glyph::new("base");
        base.contours.push(norad::Contour::new(
            [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]
                .into_iter()
                .map(|(x, y)| {
                    norad::ContourPoint::new(x, y, norad::PointType::Line, false, None, None)
                })
                .collect(),
            None,
        ));
        font.default_layer_mut().insert_glyph(base);
        font.default_layer_mut()
            .insert_glyph(norad::Glyph::new("target"));
        font.save(&path).expect("the component fixture saves");

        let mut workspace = Workspace::open(&path).expect("the component fixture opens");
        let target = workspace.font.index_of("target").unwrap();
        workspace.open_glyph(target);
        workspace.inspector.component_base_buf = "missing".into();
        workspace.command_add_component();
        assert!(projected_glyph(&workspace.session).components.is_empty());
        assert!(workspace.history_step_count(false) == 0);
        workspace.inspector.component_base_buf = "target".into();
        workspace.command_add_component();
        assert!(projected_glyph(&workspace.session).components.is_empty());
        assert!(workspace.history_step_count(false) == 0);
        workspace.inspector.component_base_buf = "base".into();
        workspace.command_add_component();
        assert_eq!(projected_glyph(&workspace.session).components.len(), 1);
        assert_eq!(workspace.session.selected_component_aligned(), Some(true));
        workspace.command_toggle_component_alignment();
        assert_eq!(workspace.session.selected_component_aligned(), Some(false));
        workspace.apply_op(|session| session.nudge(30.0, 40.0));
        assert_eq!(
            projected_glyph(&workspace.session).components[0]
                .transform
                .x_offset,
            30.0
        );
        workspace.undo_active_edit(false);
        assert_eq!(
            projected_glyph(&workspace.session).components[0]
                .transform
                .x_offset,
            0.0
        );
        workspace.undo_active_edit(false);
        assert_eq!(workspace.session.selected_component_aligned(), Some(true));
        workspace.undo_active_edit(false);
        assert!(projected_glyph(&workspace.session).components.is_empty());
        workspace.undo_active_edit(true);
        assert_eq!(projected_glyph(&workspace.session).components.len(), 1);
        workspace.undo_active_edit(true);
        assert_eq!(workspace.session.selected_component_aligned(), Some(false));
        workspace.undo_active_edit(true);
        assert_eq!(
            projected_glyph(&workspace.session).components[0]
                .transform
                .y_offset,
            40.0
        );
        assert!(workspace.save());

        let reopened = Workspace::open(&path).expect("the edited component fixture reopens");
        let reopened_font = reopened.font.font_snapshot();
        let component = &reopened_font.get_glyph("target").unwrap().components[0];
        assert_eq!(component.base.as_str(), "base");
        assert_eq!(component.transform.x_offset, 30.0);
        assert_eq!(component.transform.y_offset, 40.0);
        std::fs::remove_dir_all(path).expect("the component fixture is removed");
    }

    #[test]
    fn component_selection_cancel_duplicate_and_delete_keep_stable_identity() {
        let path = std::env::temp_dir().join(format!(
            "runebender-xilem-component-selection-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        let mut font = norad::Font::new();
        let mut base = norad::Glyph::new("base");
        base.contours.push(norad::Contour::new(
            [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]
                .into_iter()
                .map(|(x, y)| {
                    norad::ContourPoint::new(x, y, norad::PointType::Line, false, None, None)
                })
                .collect(),
            None,
        ));
        font.default_layer_mut().insert_glyph(base);
        let mut target = norad::Glyph::new("target");
        target.components.push(norad::Component::new(
            norad::Name::new("base").unwrap(),
            norad::AffineTransform::default(),
            None,
        ));
        font.default_layer_mut().insert_glyph(target);
        font.save(&path).expect("the component fixture saves");

        let mut workspace = Workspace::open(&path).expect("the component fixture opens");
        let target = workspace.font.index_of("target").unwrap();
        workspace.open_glyph(target);
        let component = workspace
            .session
            .component_at(Point::new(50.0, 50.0))
            .expect("the component is hit-testable");
        assert!(Arc::make_mut(&mut workspace.session).select_component_id(component));
        assert!(!Arc::make_mut(&mut workspace.session).drag_component_by(10.0, 0.0));
        assert!(workspace.session.pending_canonical.is_none());

        workspace.command_toggle_component_alignment();
        assert_eq!(workspace.session.selected_component, Some(component));
        assert_eq!(
            workspace.session.component_at(Point::new(50.0, 50.0)),
            Some(component),
            "canonical reload rebuilds the hit-test cache without changing identity"
        );

        let mut cancelled = (*workspace.session).clone();
        assert!(cancelled.drag_component_by(10.0, 5.0));
        cancelled.cancel_component_drag();
        assert!(cancelled.pending_canonical.is_none());
        assert_eq!(
            cancelled.component_at(Point::new(50.0, 50.0)),
            Some(component)
        );
        assert_eq!(
            projected_glyph(&cancelled).components[0].transform,
            norad::AffineTransform::default()
        );
        assert_eq!(
            workspace.sync_session_from(&mut cancelled),
            crate::application::editor::session::SessionSyncOutcome::Unchanged
        );

        workspace.apply_op(|session| session.duplicate());
        let duplicate = workspace
            .session
            .selected_component
            .expect("the duplicate is selected by stable identity");
        assert_ne!(duplicate, component);
        assert!(workspace.session.component_selected(1));
        assert_eq!(projected_glyph(&workspace.session).components.len(), 2);

        workspace.apply_op(|session| session.delete_selected());
        assert_eq!(projected_glyph(&workspace.session).components.len(), 1);
        assert_eq!(workspace.session.selected_component, None);

        workspace.undo_open_glyph(false);
        assert_eq!(workspace.session.selected_component, Some(duplicate));
        assert_eq!(projected_glyph(&workspace.session).components.len(), 2);
        workspace.undo_open_glyph(false);
        assert_eq!(workspace.session.selected_component, Some(component));
        assert_eq!(projected_glyph(&workspace.session).components.len(), 1);
        workspace.undo_open_glyph(true);
        assert_eq!(workspace.session.selected_component, Some(duplicate));
        assert_eq!(projected_glyph(&workspace.session).components.len(), 2);
        workspace.undo_open_glyph(true);
        assert_eq!(workspace.session.selected_component, None);
        assert_eq!(projected_glyph(&workspace.session).components.len(), 1);

        std::fs::remove_dir_all(path).expect("the component fixture is removed");
    }

    #[test]
    fn moving_an_anchor_realigns_a_locked_mark_component() {
        let path = std::env::temp_dir().join(format!(
            "runebender-xilem-attachment-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        let mut font = norad::Font::new();
        let mut mark = norad::Glyph::new("mark");
        mark.anchors.push(norad::Anchor::new(
            20.0,
            30.0,
            norad::Name::new("_top").ok(),
            None,
            None,
        ));
        font.default_layer_mut().insert_glyph(mark);
        let mut target = norad::Glyph::new("target");
        target.anchors.push(norad::Anchor::new(
            300.0,
            500.0,
            norad::Name::new("top").ok(),
            None,
            None,
        ));
        let mut component = norad::Component::new(
            norad::Name::new("mark").unwrap(),
            norad::AffineTransform::default(),
            None,
        );
        let mut lib = component.lib().cloned().unwrap_or_default();
        let mut alignment =
            runebender::font::model::glyph_metadata::ComponentAlignment::take_from_lib(&mut lib);
        assert!(alignment.set_disabled(true));
        alignment.write_to_lib(&mut lib);
        component.replace_lib(lib);
        target.components.push(component);
        font.default_layer_mut().insert_glyph(target);
        font.save(&path).expect("the attachment fixture saves");

        let mut workspace = Workspace::open(&path).expect("the attachment fixture opens");
        let target = workspace.font.index_of("target").unwrap();
        workspace.open_glyph(target);
        assert!(Arc::make_mut(&mut workspace.session).select_component(0));
        assert_eq!(workspace.session.selected_component_aligned(), Some(false));
        workspace.command_toggle_component_alignment();
        assert_eq!(workspace.session.selected_component_aligned(), Some(true));
        let glyph = projected_glyph(&workspace.session);
        assert_eq!(glyph.components[0].transform.x_offset, 280.0);
        assert_eq!(glyph.components[0].transform.y_offset, 470.0);
        workspace.apply_op(|session| {
            let anchor = session.anchor_id_at(0).expect("canonical anchor identity");
            session.selected_anchors = std::collections::HashSet::from([anchor]);
            session.begin_point_drag();
            session.drag_points_to((100.0, 100.0), false);
            session.end_point_drag();
            true
        });
        let glyph = projected_glyph(&workspace.session);
        let component = &glyph.components[0];
        assert_eq!(component.transform.x_offset, 380.0);
        assert_eq!(component.transform.y_offset, 570.0);
        workspace.undo_active_edit(false);
        let glyph = projected_glyph(&workspace.session);
        let component = &glyph.components[0];
        assert_eq!(component.transform.x_offset, 280.0);
        assert_eq!(component.transform.y_offset, 470.0);
        workspace.undo_active_edit(false);
        let glyph = projected_glyph(&workspace.session);
        let component = &glyph.components[0];
        assert_eq!(component.transform.x_offset, 0.0);
        assert_eq!(component.transform.y_offset, 0.0);
        let mut lib = component.lib().cloned().unwrap_or_default();
        assert!(
            runebender::font::model::glyph_metadata::ComponentAlignment::take_from_lib(&mut lib,)
                .is_disabled()
        );
        std::fs::remove_dir_all(path).expect("the attachment fixture is removed");
    }

    #[test]
    fn save_reopen_keeps_kerning_groups_in_every_master() {
        let (dir, designspace) = two_master_designspace("designspace-kerning");
        let mut workspace = Workspace::open(&designspace).expect("the designspace opens");
        workspace.filters.filter = "A".into();
        workspace.new_glyph();
        workspace.set_kern_group(true, "A".into());
        assert!(workspace.save());

        let mut reopened = Workspace::open(&designspace).expect("the saved designspace reopens");
        assert_eq!(reopened.font.kern_group("A", true), "public.kern1.A");
        reopened.set_master(1);
        assert_eq!(reopened.font.kern_group("A", true), "public.kern1.A");
        std::fs::remove_dir_all(dir).expect("the designspace fixture is removed");
    }

    #[test]
    fn untitled_save_cancellation_failure_and_success_preserve_the_document() {
        let mut workspace = Workspace::untitled().unwrap();
        let logical_source = workspace.font.source().to_path_buf();
        let directory = logical_source.parent().unwrap().with_extension("save-test");
        std::fs::create_dir(&directory).unwrap();
        let index = workspace.font.index_of("A").unwrap();
        workspace.open_glyph(index);
        workspace.set_advance_from_buf("710".into());
        assert!(workspace.modified);
        assert!(!workspace.save_as_selected(None));
        assert!(workspace.untitled && workspace.modified);
        assert!(!logical_source.exists());
        // A colliding destination must not clear the edit or retarget the source.
        std::fs::create_dir(directory.join("Untitled.ufo")).unwrap();
        assert!(!workspace.save_as_selected(Some(&directory)));
        assert_eq!(workspace.font.source(), logical_source);
        assert!(workspace.untitled && workspace.modified);
        std::fs::remove_dir(directory.join("Untitled.ufo")).unwrap();
        assert!(workspace.save_as_selected(Some(&directory)));
        assert!(!workspace.untitled && !workspace.modified);
        assert_eq!(workspace.font.source(), directory.join("Untitled.ufo"));
        assert!(!logical_source.exists());
        let reopened = Workspace::open(workspace.font.source()).unwrap();
        assert_eq!(reopened.font.glyphs.len(), 324);
        assert_eq!(
            reopened.font.glyphs[reopened.font.index_of("A").unwrap()].advance,
            710.0
        );
        // Later Save writes the chosen location without another picker.
        workspace.set_advance_from_buf("720".into());
        assert!(workspace.save());
        let reopened = Workspace::open(workspace.font.source()).unwrap();
        assert_eq!(
            reopened.font.glyphs[reopened.font.index_of("A").unwrap()].advance,
            720.0
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn new_font_keeps_a_dirty_document_open() {
        let path = std::env::temp_dir().join(format!(
            "runebender-xilem-new-dirty-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        norad::Font::new()
            .save(&path)
            .expect("the empty UFO fixture saves");
        let mut workspace = Workspace::open(&path).expect("the fixture opens");
        let source = workspace.font.source().to_path_buf();
        workspace.modified = true;

        workspace.new_font();

        assert_eq!(workspace.font.source(), source);
        assert!(workspace.modified);
        assert_eq!(
            workspace.note,
            "Save or discard changes before creating a new font"
        );
        std::fs::remove_dir_all(path).expect("the empty UFO fixture is removed");
    }

    #[test]
    fn new_font_replaces_a_clean_workspace_with_a_canonical_project() {
        let directory = std::env::temp_dir().join(format!(
            "runebender-xilem-new-canonical-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        std::fs::create_dir(&directory).expect("the fixture directory is created");
        let original = directory.join("Original.ufo");
        norad::Font::new()
            .save(&original)
            .expect("the original fixture saves");
        let mut workspace = Workspace::open(&original).expect("the original fixture opens");

        workspace.new_font();

        assert!(workspace.untitled);
        assert!(!workspace.modified);
        assert!(!directory.join("Untitled.ufo").exists());
        assert_eq!(workspace.font.project.glyph_names().count(), 324);
        let source = workspace.font.project.source_id(0).unwrap();
        let layer = workspace
            .font
            .project
            .document_source(source)
            .unwrap()
            .default_layer();
        assert_eq!(
            workspace
                .font
                .project
                .document_layer("space", &layer)
                .unwrap()
                .width(),
            260.0
        );
        assert!(!workspace.font.source().exists());
        std::fs::remove_dir_all(directory).expect("the fixture directory is removed");
    }

    #[test]
    fn save_reports_failure_for_an_unwritable_source() {
        let project = runebender::font::project::Project::from_source(
            runebender::font::project::SourceInput::from_font(
                norad::Font::new(),
                "/dev/null/runebender-test.ufo".into(),
            ),
        )
        .expect("valid source fixture");
        let mut workspace = Workspace::from_model(FontModel::from_project(project))
            .expect("the in-memory fixture opens");
        workspace.modified = true;

        assert!(!workspace.save());
        assert!(workspace.modified, "a failed save must remain dirty");
        assert!(workspace.note.starts_with("Save failed:"));
    }

    #[test]
    fn view_menu_commands_update_reference_masters_and_sample_text() {
        let (dir, designspace) = two_master_designspace("view-menu");
        let mut workspace = Workspace::open(&designspace).expect("the designspace opens");
        workspace.filters.filter = "A".into();
        workspace.new_glyph();

        workspace.dispatch(crate::application::app_action::AppAction::ShowAllMasters);
        assert!(workspace.show_all_masters);
        assert_eq!(workspace.reference_layers.len(), 1);
        assert!(
            !workspace
                .reference_layers
                .contains(&workspace.font.active())
        );

        workspace.set_master(1);
        assert!(
            !workspace
                .reference_layers
                .contains(&workspace.font.active())
        );
        workspace.dispatch(crate::application::app_action::AppAction::NextSampleString);
        assert_eq!(workspace.sample_index, 1);
        assert_eq!(workspace.preview.preview_text, "nnonoonoo");
        workspace.dispatch(crate::application::app_action::AppAction::PreviousSampleString);
        assert_eq!(workspace.sample_index, 0);
        assert_eq!(workspace.preview.preview_text, "HHOHOHOO");

        workspace.dispatch(crate::application::app_action::AppAction::GridLines);
        assert!(workspace.view.grid_lines);
        workspace.dispatch(crate::application::app_action::AppAction::GridDots);
        assert!(!workspace.view.grid_lines);
        workspace.dispatch(crate::application::app_action::AppAction::MeasureSizes);
        workspace.dispatch(crate::application::app_action::AppAction::MeasureSpans);
        assert!(workspace.view.sizes && workspace.view.spans);
        workspace.dispatch(crate::application::app_action::AppAction::MeasureAllOff);
        assert!(!workspace.view.sizes && !workspace.view.spans);

        std::fs::remove_dir_all(dir).expect("the designspace fixture is removed");
    }
}
