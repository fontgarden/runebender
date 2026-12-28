// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Files: opening a project, reloading it when the sources change, saving, and a new font.

use crate::application::controller::features::{
    chat, graph, local_ai, scripts, sketch, voice, weight_debt,
};
use crate::application::controller::session::Session;
use crate::application::design;
use crate::application::design::controls::icon_button::CommandHintOwner;
use crate::application::design::theme::Palette;
use crate::application::env::LaunchOptions;
use crate::application::state::font_model::FontModel;
use crate::application::state::workspace::{Mode, Sel, Sort, Tab, TextContext, Tool, Workspace};
use crate::application::views::modes;
use crate::application::views::modes::glyph_grid::cells_of;
use crate::application::views::panels::sections::metric_bufs;
use crate::application::views::panels::tabs::Rail;
#[cfg(not(target_arch = "wasm32"))]
use crate::application::{
    state::font_model::{background_documents, submit_document_job},
    state::workspace::{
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
    let mut roots: Vec<_> = if let Some(foreign) = project.foreign_source() {
        vec![foreign.path.clone()]
    } else {
        let mut paths: Vec<_> = project
            .document_sources()
            .map(|source| source.path().to_owned())
            .collect();
        paths.extend(project.export_source().map(ToOwned::to_owned));
        paths
    };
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
                self.file_notice("Loading".into());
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
        let standard =
            runebender::font::standard::DesignStandard::detect_for_project(&font.project);
        let modified = font.project.is_modified();
        let features_buf = font.feature_text().to_owned();
        for warning in font.project.import_warnings() {
            tracing::warn!(%warning, "Source import skipped an unreadable item");
        }
        let theme_id = crate::application::services::themes::catalog().initial_id();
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
        let notifications =
            crate::application::state::workspace::notifications::Notifications::default();
        let font_info_drafts =
            crate::application::state::workspace::FontInfoDrafts::from_info(font.font_info());
        let multi_master = font.master_count() > 1;
        let mut app = Self {
            #[cfg(not(target_arch = "wasm32"))]
            notifications: notifications.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            disk_watch: crate::application::state::workspace::watch::DiskWatch::default(),
            fullscreen: false,
            document_id: NEXT_DOCUMENT_ID.fetch_add(1, Ordering::Relaxed),
            font,
            palette,
            cells,
            interp_preview_cache: std::cell::RefCell::new(None),
            mode,
            font_info_tab: crate::application::state::workspace::FontInfoTab::Font,
            selected: open.or(first),
            multi_selected: Arc::new(std::collections::HashSet::new()),
            history_views: std::collections::BTreeMap::default(),
            detail: false,
            list: options.list,
            rail: Rail::Glyphs,
            masters_map: multi_master,
            masters_map_axes: [0, 1],
            axis_preview: crate::application::state::workspace::AxisPreviewState::default(),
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
                set.extend(
                    [
                        "Global Scripts",
                        "Sidebar Waterfall",
                        "Basic Latin",
                        "Basic Arabic",
                        "Basic Hebrew",
                        "Editor Layers",
                        "Proof",
                        "Glyph",
                        "Editor Glyph",
                        "Font info",
                        "Designspace",
                        "Dimensions",
                        "Advanced",
                        "Kerning",
                        "Groups",
                        "Compare",
                        "Features",
                        "Google Fonts QA",
                        "Related",
                        "Mark",
                        "Shaping",
                        "Path Operations",
                        "Background",
                        "Measure",
                        "Filters",
                        "Curves",
                        "Transformations",
                        "Multi-Master",
                        "Compatibility",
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
                if !multi_master {
                    set.insert(Cow::Borrowed("Masters"));
                    set.insert(Cow::Borrowed("Axes"));
                }
                set
            },
            clipboard: Vec::new(),
            show_background,
            show_mark_cloud: options.mark_cloud,
            image_cache: Arc::default(),
            image_adjust: crate::application::controller::features::trace::ImageAdjust::default(),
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
            inspector: crate::application::state::workspace::InspectorDrafts {
                layer_name_buf: "sketch".into(),
                advance_buf: format!("{}", round_units(session.advance())),
                lsb_buf: metric_bufs(&session).0,
                rsb_buf: metric_bufs(&session).1,
                v_advance_buf: String::new(),
                v_origin_buf: String::new(),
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
                production_name_draft: None,
                coord_y_buf: String::new(),
                coord_w_buf: String::new(),
                coord_h_buf: String::new(),
                rotate_deg_buf: String::new(),
                scale_pct_buf: String::new(),
                slant_buf: String::new(),
                stroke_buf: String::new(),
                offset_buf: String::new(),
                extrude_buf: String::new(),
                roughen_buf: String::new(),
                roughen_seed: 0,
                kern_filter_buf: String::new(),
                kern_exceptions_only: false,
                kern_page: 0,
                kern_first_buf: String::new(),
                kern_second_buf: String::new(),
                kern_value_buf: String::new(),
                kerning_queue_index: 0,
                kerning_audit_note: None,
                group_name_buf: String::new(),
                group_filter_buf: String::new(),
                group_page: 0,
                expanded_groups: std::collections::BTreeSet::new(),
                features_buf,
                features_edited: false,
                features_status: None,
                features_diagnostics: Vec::new(),
                font_info: font_info_drafts,
                designspace: crate::application::state::workspace::DesignspaceDrafts::default(),
                smart_axis: crate::application::state::workspace::SmartAxisDrafts::default(),
                family_check: None,
                family_check_error: None,
            },
            session,
            interpolation:
                crate::application::controller::features::interpolation::InterpolationState::default(
                ),
            tool,
            tool_before_space_pan: None,
            sketch,
            editor_focus: Arc::new(std::sync::Mutex::new(None)),
            command_hint_owner: CommandHintOwner::default(),
            modified,
            untitled: false,
            standard,
            specimen_trace_mode: crate::application::state::workspace::SpecimenTraceMode::Auto,
            dropped_specimen: None,
            specimen_intake: None,
            source_roots,
            source_fingerprint,
            note: String::new(),
            ui_actions: Vec::new(),
            ui_action_sequence: 0,
            view,
            initial_text,
            has_text_session,
            cell_size: 96.0,
            rail_cell_size: design::RAIL_CELL_SIZE,
            axis_values,
            text_proof_selection: None,
            review: crate::application::controller::features::review::ReviewState::default(),
            reference_layers: std::collections::HashSet::new(),
            visible_layers: std::collections::BTreeSet::new(),
            show_all_masters: false,
            edit_all_masters: false,
            off_master_edit_mode: crate::application::state::workspace::OffMasterEditMode::ReadOnly,
            live_instance_strip: false,
            sample_index: 0,
            graph: graph::GraphState::default(),
            #[cfg(unix)]
            live_graph: None,
            pieces: crate::application::state::pieces::PieceCache::default(),
            model: crate::application::services::model::ModelState::default(),
            debt: weight_debt::WeightDebtState::default(),
            scripts: scripts::ScriptsState::default(),
            #[cfg(unix)]
            live: runebender::automation::live_socket::Server::start_notifying(move || {
                notifications.ready(
                    crate::application::state::workspace::notifications::BackgroundJob::Live,
                );
            })
            .inspect_err(|error| tracing::warn!(%error, "Live tools unavailable"))
            .ok(),
            #[cfg(unix)]
            pending_live_approval: None,
            #[cfg(unix)]
            connected_ai: None,
            #[cfg(unix)]
            agent_sessions: std::collections::BTreeMap::new(),
            #[cfg(unix)]
            proof_jobs: super::super::live_proofs::LiveProofSession::default(),
            filters: crate::application::state::workspace::FilterState {
                missing_review: None,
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
            preview: crate::application::state::workspace::PreviewState {
                // An empty override previews the active glyph itself, which is
                // GPUI's resting edit state. Shaping text remains opt-in through
                // the inspector, sample commands, or the headless environment.
                proof_drag_gap: None,
                preview_text: options.preview_text.clone().unwrap_or_default(),
                preview_blur: options.preview_blur,
                preview_visible: true,
                preview_invert: options.preview_invert,
                proof_view: options.proof_view.is_some(),
                proof_samples: crate::application::services::proof_samples::ProofSamples::default(),
                panel_sample: None,
                panel_proof_size: modes::specimen::LIVE_EM_DEFAULT,
                panel_vertical: false,
                preview_view: crate::application::state::pieces::PreviewView::default(),
            },
            jobs: crate::application::state::workspace::BackgroundJobs {
                export_job: None,
                qa: crate::application::state::workspace::QaState::default(),
                script_jobs: None,
                #[cfg(not(target_arch = "wasm32"))]
                file_job: None,
            },
            ai_tools: crate::application::state::workspace::AiToolsState {
                sketch_trace: None,
                sketch_models: crate::application::state::local_models::discover(),
                sketch_selected_model: "virtua-12m-v1".into(),
                // A designer's sketch supplies the form; letter identity must not replace it.
                sketch_identity: 0.0,
                train: crate::application::services::train::TrainState::default(),
                ai: local_ai::LocalAiState::default(),
                shapes: crate::application::controller::features::ai_shapes::AiShapesState::default(
                ),
                chat: chat::ChatState::default(),
                voice: voice::VoiceState::default(),
                ai_clients: crate::application::state::workspace::AiClientInstallStatus::default(),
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
        app.refresh_ai_client_status();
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
        overwrite: Option<(u64, runebender::font::project::ReviewedDiskChanges)>,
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
            let overwritten = overwrite.is_some();
            let result = if let Some(directory) = &directory {
                project.save_as(directory)
            } else {
                let observed = source_fingerprint(&roots);
                if let Some((allowed, reviewed)) = overwrite {
                    if observed != allowed {
                        return Err("The sources changed again while confirming the save".into());
                    }
                    project.save_overwriting_disk_changes(reviewed)
                } else if observed != baseline {
                    return Ok(WorkspaceIoResult::Conflict(
                        observed,
                        project.review_disk_changes()?,
                    ));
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
                overwritten,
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
            Ok(WorkspaceIoResult::Conflict(observed, reviewed)) => {
                if !current || self.inspector.features_edited || self.session.gesture_in_progress()
                {
                    self.note =
                        "Sources changed on disk. Save again to review the conflict.".into();
                    return Some(false);
                }
                match super::dialogs::save_conflict() {
                    SaveConflict::SaveAs if self.command_save_as() => None,
                    SaveConflict::Overwrite => {
                        (!self.start_save_job(None, Some((observed, reviewed)))).then_some(false)
                    }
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
        let saved = if disk_changed {
            let reviewed = match self.font.project.review_disk_changes() {
                Ok(reviewed) => reviewed,
                Err(error) => {
                    self.note = format!("Could not review changes on disk: {error}");
                    return false;
                }
            };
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
            self.font
                .project
                .save_overwriting_disk_changes(reviewed)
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
        if let Some(build) = self.font.family_build.clone() {
            let index = self.font.family_source_index().unwrap_or(0);
            let reopened = runebender::formats::gftools_config::FamilyBuild::read(&build.path)
                .map(Arc::new)
                .and_then(|fresh| {
                    let clamped = index.min(fresh.sources.len().saturating_sub(1));
                    FontModel::open_family_source(fresh, clamped)
                })
                .and_then(Self::from_model);
            self.install_reload(reopened);
            return;
        }
        let source = reload_path(&self.font).to_path_buf();
        self.install_reload(Self::open(&source));
    }

    /// Switch to another source declared in the active `gftools` family configuration (for example Roman <-> Italic).
    pub(crate) fn switch_family_source(&mut self, index: usize) -> bool {
        let Some(build) = self.font.family_build.clone() else {
            return false;
        };
        if self.font.family_source_index() == Some(index) {
            return false;
        }
        if self.modified {
            self.note = "Save changes before switching family source".into();
            return false;
        }
        let label = build
            .sources
            .get(index)
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .unwrap_or("source")
            .to_owned();
        let opened = FontModel::open_family_source(build, index).and_then(Self::from_model);
        let ok = opened.is_ok();
        self.install_reload(opened);
        if ok {
            self.note = format!("Switched to {label}");
        }
        ok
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
        Self::untitled_with_standard(crate::application::services::config::design_standard())
    }

    /// Create a pristine template initialized to `standard` without writing any files.
    pub(crate) fn untitled_with_standard(
        standard: runebender::font::standard::DesignStandard,
    ) -> Result<Self, String> {
        // The engine needs a logical source path, but this location is never created.
        // A private namespace prevents unrelated disk files from becoming this document.
        let path = std::env::temp_dir()
            .join(format!(
                "Runebender-Untitled-{}-{}",
                std::process::id(),
                NEXT_DOCUMENT_ID.fetch_add(1, Ordering::Relaxed),
            ))
            .join("Untitled.ufo");
        let mut project =
            runebender::font::project::Project::new_font_with_standard(path, standard);
        // Establish the template as the edit baseline, independently of its unsaved location.
        // Save As exports the entire project even before the first edit.
        project.mark_saved();
        let mut workspace = Self::from_model(FontModel::from_project(project))?;
        workspace.untitled = true;
        workspace.standard = standard;
        let spacing = standard.spec().grid.editor_grid_spacing;
        Arc::make_mut(&mut workspace.session).grid_spacing = spacing;
        for tab in &mut workspace.tabs {
            Arc::make_mut(&mut tab.session).grid_spacing = spacing;
        }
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

mod tests;
