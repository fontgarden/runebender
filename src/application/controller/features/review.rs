// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Session-only glyph review: a pinned Before and live Working, or an explicitly chosen proposal.
//!
//! This state owns no font mutations. Applying a proposal uses the existing guarded Project
//! operations, and the single-glyph view never silently installs an atomic multi-glyph candidate.

use std::sync::{Arc, Mutex};

use masonry::kurbo::BezPath;
use runebender::analysis::binary_diff::{BinaryDiffReport, diff_compiled_fonts};
use runebender::analysis::google_fonts::{QaInput, QaProfile, QaReport, Severity};
use runebender::font::compiler::CompiledFont;
use runebender::font::project::Project;
use runebender::font::variable::SourceId;

use crate::application::state::workspace::{QaSettings, Workspace};

/// How the same comparison drawings are presented.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ReviewMode {
    /// Show both versions beside one another.
    #[default]
    Compare,
    /// Show either version in the same drawing field.
    Toggle,
    /// Read the same sample at descending sizes.
    Waterfall,
    /// Read selectable, wrapped text.
    Text,
}

/// The geometry and spacing of one frozen or live review drawing.
#[derive(Clone, Debug)]
pub(crate) struct ReviewDrawing {
    pub(crate) outline: Arc<BezPath>,
    pub(crate) advance: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ReviewIdentity {
    document: u64,
    source: SourceId,
    glyph: String,
}

#[derive(Clone, Debug)]
struct ReviewBaseline {
    identity: ReviewIdentity,
    drawing: ReviewDrawing,
    font: super::review_reading::CompileJob,
}

/// Maximum reference binary size loaded from disk (64 MiB).
#[cfg(not(target_arch = "wasm32"))]
const MAX_REFERENCE_BINARY_BYTES: u64 = 64 * 1024 * 1024;

/// Cached diff report keyed by `(document_revision, axis_coordinate_bits)`.
type CachedBinaryDiff = Option<((u64, Vec<u64>), Arc<BinaryDiffReport>)>;

/// Loaded compiled reference binary and its revision-cached diff against the live font.
#[derive(Debug)]
pub(crate) struct ReferenceBinaryDiff {
    pub(crate) label: String,
    pub(crate) font: Arc<CompiledFont>,
    cached_report: Mutex<CachedBinaryDiff>,
}

#[derive(Default)]
struct ReferencePathPen(BezPath);

impl skrifa::outline::OutlinePen for ReferencePathPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to((f64::from(x), f64::from(y)));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to((f64::from(x), f64::from(y)));
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.0.quad_to(
            (f64::from(cx0), f64::from(cy0)),
            (f64::from(x), f64::from(y)),
        );
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.curve_to(
            (f64::from(cx0), f64::from(cy0)),
            (f64::from(cx1), f64::from(cy1)),
            (f64::from(x), f64::from(y)),
        );
    }

    fn close(&mut self) {
        self.0.close_path();
    }
}

/// View preferences and one bounded, in-memory Before snapshot.
#[derive(Debug, Default)]
pub(crate) struct ReviewState {
    pub(crate) agent_vision: bool,
    pub(crate) last_vision: Option<runebender::ui::graph::ImmutablePng>,
    pub(crate) mode: ReviewMode,
    pub(crate) pencil: bool,
    pub(crate) annotations: Arc<Mutex<crate::application::widgets::proof_pencil::Ink>>,
    /// Proof-only appearance; the surrounding editor retains its selected theme.
    pub(crate) dark: bool,
    pub(crate) reading: super::review_reading::ReadingState,
    pub(crate) show_before: bool,
    pub(crate) reference_binary: Option<ReferenceBinaryDiff>,
    baseline: Option<ReviewBaseline>,
    qa: Mutex<Option<(ReviewQaKey, ReviewQaJob)>>,
}

#[derive(Debug, PartialEq, Eq)]
struct ReviewQaKey {
    identity: ReviewIdentity,
    document_revision: u64,
    task: String,
    proposal_revision: String,
    profile: QaProfile,
    glyphset: Option<&'static str>,
}

#[derive(Debug, Clone, Copy)]
struct ReviewQaCounts {
    fixed: usize,
    regressed: usize,
}

type ReviewQaResult = Result<ReviewQaCounts, String>;

#[derive(Debug, Default)]
struct ReviewQaJob(Arc<Mutex<Option<ReviewQaResult>>>);

impl ReviewQaJob {
    fn start(
        before: Project,
        after: Result<Project, String>,
        settings: QaSettings,
        _notify: impl FnOnce() + Send + 'static,
    ) -> Self {
        let job = Self::default();
        let output = job.0.clone();
        let compare = |before: QaReport, after: QaReport| {
            let compiled = |report: &QaReport| {
                report
                    .findings
                    .iter()
                    .any(|finding| finding.id == "compile" && finding.severity == Severity::Pass)
            };
            if !compiled(&before) || !compiled(&after) {
                return Err("Both revisions must compile".into());
            }
            let delta = after.delta_from(&before);
            Ok(ReviewQaCounts {
                fixed: delta.fixed.len(),
                regressed: delta.regressed.len(),
            })
        };
        let capture = move |project: &Project| {
            QaInput::capture(project, settings.glyphset.map(str::to_owned))
                .map(|input| input.with_profile(settings.profile))
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            use crate::application::env::CompileMode;

            let mode = CompileMode::current();
            let compute = move || {
                let result = after
                    .and_then(|after| compare(capture(&before)?.run().0, capture(&after)?.run().0));
                *output.lock().unwrap_or_else(|error| error.into_inner()) = Some(result);
                if mode == CompileMode::Background {
                    _notify();
                }
            };
            match mode {
                CompileMode::Background => {
                    std::thread::spawn(compute);
                }
                CompileMode::Blocking => compute(),
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            use crate::application::services::font_worker;

            async fn run(input: QaInput) -> Result<QaReport, String> {
                let snapshot = serde_json::to_vec(&input).map_err(|error| error.to_string())?;
                let bytes = font_worker::check_google_fonts(snapshot)
                    .await
                    .map_err(|error| error.as_string().unwrap_or_else(|| format!("{error:?}")))?;
                serde_json::from_slice(&bytes.to_vec()).map_err(|error| error.to_string())
            }

            // Capture on the editor thread before dispatching to the font worker.
            let inputs = after.and_then(|after| Ok((capture(&before)?, capture(&after)?)));
            wasm_bindgen_futures::spawn_local(async move {
                let result = async {
                    let (before, after) = inputs?;
                    compare(run(before).await?, run(after).await?)
                }
                .await;
                *output.lock().unwrap_or_else(|error| error.into_inner()) = Some(result);
                font_worker::preview_finished();
            });
        }
        job
    }

    fn result(&self) -> Option<ReviewQaResult> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }
}

/// One coherent comparison, including the scope that its Apply action can change.
pub(crate) struct ReviewComparison {
    pub(crate) glyph: String,
    pub(crate) before: Option<ReviewDrawing>,
    pub(crate) working: ReviewDrawing,
    pub(crate) left_caption: &'static str,
    pub(crate) right_caption: &'static str,
    pub(crate) proposal_task: Option<String>,
    pub(crate) proposal_glyph_count: usize,
    pub(crate) can_apply_glyph: bool,
    pub(crate) message: Option<String>,
}

/// Limits the editor's word proof to a short sample of printable words.
#[cfg(unix)]
pub(crate) fn valid_spacing_words(words: &[String]) -> bool {
    (1..=8).contains(&words.len())
        && words.iter().all(|word| {
            (1..=48).contains(&word.chars().count())
                && !word.chars().any(|ch| ch.is_whitespace() || ch.is_control())
        })
}

impl Workspace {
    fn review_identity(&self) -> Option<ReviewIdentity> {
        Some(ReviewIdentity {
            document: self.document_id,
            source: self.font.project.source_id(self.font.active())?,
            glyph: self.session.glyph_name.clone(),
        })
    }

    fn review_working_drawing(&self) -> ReviewDrawing {
        let mut outline = (*self.session.outline_arc()).clone();
        outline.extend((*self.session.components_arc()).clone());
        ReviewDrawing {
            outline: Arc::new(outline),
            advance: self.session.advance(),
        }
    }

    fn capture_review_before(&self) -> Option<ReviewBaseline> {
        if !self.on_active_master() {
            return None;
        }
        Some(ReviewBaseline {
            identity: self.review_identity()?,
            drawing: self.review_working_drawing(),
            font: super::review_reading::CompileJob::new(
                runebender::font::compiler::proof::capture(&self.font.project)
                    .map_err(String::from),
                self.review_compiler_notification(),
            ),
        })
    }

    pub(crate) fn review_before_font(&self) -> Option<&super::review_reading::CompileJob> {
        self.review
            .baseline
            .as_ref()
            .filter(|before| before.identity.document == self.document_id)
            .map(|before| &before.font)
    }

    fn reference_binary_axis_coords(&self) -> Vec<(String, f32)> {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "OpenType user-space axis coordinates are f32"
        )]
        self.font
            .axes
            .iter()
            .enumerate()
            .map(|(index, axis)| {
                let value = self.axis_values.get(index).copied().unwrap_or(axis.default);
                (axis.tag.clone(), value as f32)
            })
            .collect()
    }

    /// Load a compiled OpenType or TrueType binary from memory for live Proof diffing.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            dead_code,
            reason = "browser builds load reference binaries from memory rather than disk"
        )
    )]
    pub(crate) fn load_reference_binary_diff_bytes(
        &mut self,
        label: String,
        bytes: Vec<u8>,
    ) -> Result<(), String> {
        let font = CompiledFont::from_bytes(bytes).map_err(|error| error.to_string())?;
        self.review.reference_binary = Some(ReferenceBinaryDiff {
            label: label.clone(),
            font: Arc::new(font),
            cached_report: Mutex::new(None),
        });
        self.review.agent_vision = false;
        self.note = format!("Comparing against {label}");
        Ok(())
    }

    /// Read a compiled OpenType or TrueType font file from disk for live Proof diffing.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn load_reference_binary_diff(
        &mut self,
        path: &std::path::Path,
    ) -> Result<(), String> {
        let metadata = std::fs::metadata(path)
            .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
        if metadata.len() > MAX_REFERENCE_BINARY_BYTES {
            return Err(format!(
                "{} exceeds the {} MiB reference binary limit",
                path.display(),
                MAX_REFERENCE_BINARY_BYTES / (1024 * 1024)
            ));
        }
        let bytes = std::fs::read(path)
            .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
        let label = path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("reference.ttf")
            .to_owned();
        self.load_reference_binary_diff_bytes(label, bytes)
    }

    /// Open a native file chooser to load a compiled reference binary for Proof diffing.
    pub(crate) fn choose_reference_binary_diff(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(path) = rfd::FileDialog::new()
                .add_filter("OpenType / TrueType Font", &["ttf", "otf"])
                .pick_file()
            else {
                return;
            };
            if let Err(error) = self.load_reference_binary_diff(&path) {
                self.note = format!("Could not load reference binary: {error}");
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.note = "Reference binary picker is unavailable in the browser build".into();
        }
    }

    /// Clear the active reference binary and return Proof comparison to the pinned baseline.
    pub(crate) fn clear_reference_binary_diff(&mut self) {
        self.review.reference_binary = None;
        self.note = "Cleared reference binary comparison".into();
    }

    /// Display label of the loaded reference binary, when one is active.
    pub(crate) fn reference_binary_label(&self) -> Option<&str> {
        self.review
            .reference_binary
            .as_ref()
            .map(|reference| reference.label.as_str())
    }

    /// Diff the loaded reference binary against the live compiled working font, cached per
    /// document revision and axis location.
    pub(crate) fn reference_binary_diff_report(&self) -> Option<Arc<BinaryDiffReport>> {
        let reference = self.review.reference_binary.as_ref()?;
        let working = self.font.preview_font().ok().flatten()?;
        let document_revision = self.font.project.document_revision();
        let axis_coords = self.reference_binary_axis_coords();
        let axis_bits: Vec<u64> = axis_coords
            .iter()
            .map(|(_, value)| f64::from(*value).to_bits())
            .collect();
        if let Some((cached_key, cached_report)) = reference
            .cached_report
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
            && cached_key.0 == document_revision
            && cached_key.1 == axis_bits
        {
            return Some(cached_report.clone());
        }
        let report = Arc::new(
            diff_compiled_fonts(&reference.font.bytes, &working.bytes, &axis_coords).ok()?,
        );
        *reference
            .cached_report
            .lock()
            .unwrap_or_else(|error| error.into_inner()) =
            Some(((document_revision, axis_bits), report.clone()));
        Some(report)
    }

    /// Draw one glyph's unhinted outline and advance width from the loaded reference binary at
    /// the current variation coordinates.
    pub(crate) fn reference_binary_drawing_for_glyph(
        &self,
        glyph_name: &str,
    ) -> Option<ReviewDrawing> {
        use skrifa::{
            FontRef, GlyphId, MetadataProvider as _, Tag,
            instance::{LocationRef, Size},
            outline::DrawSettings,
        };

        let reference = self.review.reference_binary.as_ref()?;
        let &raw_gid = reference.font.glyph_ids.get(glyph_name)?;
        let font = FontRef::new(&reference.font.bytes).ok()?;
        let axis_coords = self.reference_binary_axis_coords();
        let parsed: Vec<(Tag, f32)> = axis_coords
            .iter()
            .filter_map(|(tag, value)| {
                value
                    .is_finite()
                    .then(|| {
                        tag.parse::<Tag>()
                            .ok()
                            .map(|parsed_tag| (parsed_tag, *value))
                    })
                    .flatten()
            })
            .collect();
        let location = font.axes().location(parsed);
        let loc_ref = LocationRef::new(location.coords());
        let gid = GlyphId::new(raw_gid);
        let advance = f64::from(
            font.glyph_metrics(Size::unscaled(), loc_ref)
                .advance_width(gid)
                .unwrap_or(0.0),
        );
        let mut pen = ReferencePathPen::default();
        if let Some(outline) = font.outline_glyphs().get(gid) {
            outline
                .draw(DrawSettings::unhinted(Size::unscaled(), loc_ref), &mut pen)
                .ok()?;
        }
        Some(ReviewDrawing {
            outline: Arc::new(pen.0),
            advance,
        })
    }

    /// Drawing shown as Before in Proof Compare and Toggle views.
    ///
    /// Uses the loaded reference binary when active; otherwise falls back to the pinned baseline.
    pub(crate) fn review_before_drawing(&self) -> Option<ReviewDrawing> {
        if self.review.reference_binary.is_some() {
            return self.reference_binary_drawing_for_glyph(&self.session.glyph_name);
        }
        self.review
            .baseline
            .as_ref()
            .filter(|baseline| Some(&baseline.identity) == self.review_identity().as_ref())
            .map(|baseline| baseline.drawing.clone())
    }

    /// Open review with an initial Before, or return to editing without losing that snapshot.
    pub(crate) fn toggle_proof_view(&mut self) {
        self.preview.proof_view = !self.preview.proof_view;
        self.review.agent_vision = false;
        self.refresh_proof_files();
        if self.preview.proof_view
            && self
                .review
                .baseline
                .as_ref()
                .map(|baseline| &baseline.identity)
                != self.review_identity().as_ref()
        {
            self.review.baseline = self.capture_review_before();
        }
    }

    /// Pin this glyph's current drawing as Before and compare it with subsequent edits.
    pub(crate) fn pin_review_before(&mut self) {
        let Some(baseline) = self.capture_review_before() else {
            self.note = "Return to the active master before setting Before".into();
            return;
        };
        self.review.baseline = Some(baseline);
        self.review.agent_vision = false;
        self.review.show_before = false;
        self.ai_tools.ai.preview_task = None;
        self.note = format!("Before pinned for {}", self.session.glyph_name);
    }

    /// Choose a proposal by identity, or return to the pinned Before and Working comparison.
    pub(crate) fn select_review_proposal(&mut self, task: Option<String>) {
        if let Some(task) = &task
            && !self.ai_tools.ai.proposals.iter().any(|proposal| {
                proposal.task == *task && proposal.glyphs.contains(&self.session.glyph_name)
            })
        {
            self.note = "That proposal does not include this glyph in the active source".into();
            return;
        }
        self.ai_tools.ai.preview_task = task;
        self.review.agent_vision = false;
        self.review.show_before = false;
    }

    /// The selected proposal task when keyboard triage can target the open glyph.
    pub(crate) fn active_review_task(&self) -> Option<&str> {
        if !self.can_step_review_proposals() {
            return None;
        }
        let task = self.ai_tools.ai.preview_task.as_deref()?;
        self.ai_tools
            .ai
            .proposals
            .iter()
            .any(|proposal| {
                proposal.task == task && proposal.glyphs.contains(&self.session.glyph_name)
            })
            .then_some(task)
    }

    /// Whether the review surface is ready to move through pending proposals.
    pub(crate) fn can_step_review_proposals(&self) -> bool {
        self.preview.proof_view
            && !self.review.agent_vision
            && self.on_active_master()
            && !self.session.gesture_in_progress()
            && !self.ai_tools.ai.proposals.is_empty()
    }

    /// Discard the selected task through the same action as the review button.
    pub(crate) fn reject_review_proposal(&mut self) {
        if let Some(task) = self.active_review_task().map(str::to_owned) {
            self.discard_proposal(&task);
        }
    }

    /// Reject only the currently reviewed glyph from a multi-glyph proposal and advance the queue.
    pub(crate) fn reject_review_glyph(&mut self) {
        let Some(task) = self.active_review_task().map(str::to_owned) else {
            return;
        };
        let glyph = self.session.glyph_name.clone();
        self.discard_proposal_glyph(&task, &glyph);
        if self.can_step_review_proposals() {
            self.next_review_proposal();
        }
    }

    /// Move within the current source's proposal queue, starting with the open glyph.
    pub(crate) fn next_review_proposal(&mut self) {
        if !self.can_step_review_proposals() {
            return;
        }
        let mut queue = self
            .ai_tools
            .ai
            .proposals
            .iter()
            .flat_map(|proposal| {
                proposal.glyphs.iter().filter_map(|glyph| {
                    self.font
                        .index_of(glyph)
                        .map(|index| (index, proposal.task.clone()))
                })
            })
            .collect::<Vec<_>>();
        if queue.is_empty() {
            return;
        }
        queue.sort_unstable();
        let current = self.font.index_of(&self.session.glyph_name);
        let active_task = self.active_review_task();
        let next = queue
            .iter()
            .position(|(index, task)| Some(*index) == current && Some(task.as_str()) == active_task)
            .map_or_else(
                || {
                    queue
                        .iter()
                        .position(|(index, _)| Some(*index) == current)
                        .unwrap_or(0)
                },
                |index| (index + 1) % queue.len(),
            );
        let (index, task) = queue.swap_remove(next);
        if Some(index) != current {
            self.open_glyph(index);
            if !self.preview.proof_view {
                self.toggle_proof_view();
            }
        }
        self.select_review_proposal(Some(task));
    }

    /// QA summary for the exact glyph edit that Apply would install.
    pub(crate) fn review_qa_badge(&self, comparison: &ReviewComparison) -> Option<String> {
        if !comparison.can_apply_glyph {
            return None;
        }
        let task = comparison.proposal_task.as_deref()?;
        let settings = self.jobs.qa.settings;
        let key = ReviewQaKey {
            identity: self.review_identity()?,
            document_revision: self.font.project.document_revision(),
            task: task.to_owned(),
            proposal_revision: self.review_proposal_revision(task)?,
            profile: settings.profile,
            glyphset: settings.glyphset,
        };
        let mut cache = self
            .review
            .qa
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if cache
            .as_ref()
            .is_none_or(|(previous, job)| previous != &key && job.result().is_some())
        {
            let before = self.font.project.snapshot_for_worker();
            let after = self.review_proposal_qa_project(task);
            let job =
                ReviewQaJob::start(before, after, settings, self.review_compiler_notification());
            *cache = Some((key, job));
        } else if cache.as_ref().is_some_and(|(previous, _)| previous != &key) {
            return Some("Comparing proposal QA…".into());
        }
        Some(match cache.as_ref().and_then(|(_, job)| job.result()) {
            Some(Ok(counts)) => format!(
                "QA · {} fixed · {} regressed",
                counts.fixed, counts.regressed
            ),
            Some(Err(error)) => format!("Cannot compare QA: {error}"),
            None => "Comparing proposal QA…".into(),
        })
    }

    /// Compare one proposed glyph with the working master in the same reading sample.
    #[cfg(unix)]
    pub(crate) fn open_spacing_review(
        &mut self,
        task: &str,
        words: &[String],
    ) -> Result<(), String> {
        if !valid_spacing_words(words) {
            return Err("Choose one to eight words of up to 48 characters each".into());
        }
        if !self.on_active_master() {
            return Err("Return to the active master to review spacing".into());
        }
        let glyph = &self.session.glyph_name;
        let address = self
            .font
            .active_layer_address(glyph)
            .ok_or("Missing active layer")?;
        let layer = self
            .font
            .project
            .document_layer(glyph, &address.layer)
            .ok_or("Missing active glyph")?;
        if layer.codepoints().next().is_none() {
            return Err(format!("Use Compare to review the unencoded glyph {glyph}"));
        }
        if !layer
            .codepoints()
            .any(|ch| words.iter().any(|word| word.contains(ch)))
        {
            return Err(format!(
                "Include a word containing an encoded character for {glyph}"
            ));
        }
        if self.has_session_proposal(task) {
            return Err("The editor has a session candidate with this name. Choose a distinct project proposal task.".into());
        }
        self.refresh_proposals();
        let proposal = self
            .ai_tools
            .ai
            .proposals
            .iter()
            .find(|proposal| proposal.task == task)
            .ok_or("The proposal is unavailable in the active source")?;
        if proposal.glyphs.len() != 1 || proposal.glyphs[0] != self.session.glyph_name {
            return Err("Choose a proposal for the open glyph alone".into());
        }
        self.review_proposal_eligibility(task, &self.session.glyph_name)?;
        if !self.preview.proof_view {
            self.toggle_proof_view();
        }
        self.select_review_proposal(Some(task.to_owned()));
        self.review.reading.custom = words.join(" ");
        self.select_review_sample(super::review_reading::Sample::Custom);
        self.review.reading.axes.clear();
        self.review.reading.axis_buffers.clear();
        self.select_review_mode(ReviewMode::Text);
        Ok(())
    }

    /// Choose the presentation without changing the revision being inspected.
    pub(crate) fn select_review_mode(&mut self, mode: ReviewMode) {
        self.review.mode = mode;
        self.review.agent_vision = false;
    }

    /// Flip the visible revision in place, keeping Before frozen and the controls stationary.
    pub(crate) fn toggle_review_revision(&mut self) {
        if self.review.mode == ReviewMode::Toggle && self.review_comparison().before.is_some() {
            self.review.show_before = !self.review.show_before;
        }
    }

    /// Select a revision directly without a menu or a layout change.
    pub(crate) fn show_review_revision(&mut self, before: bool) {
        if self.review.mode == ReviewMode::Toggle {
            self.review.show_before = before && self.review_comparison().before.is_some();
        }
    }

    /// Describe the selected review without changing the font or replacing its pinned baseline.
    pub(crate) fn review_comparison(&self) -> ReviewComparison {
        let mut result = ReviewComparison {
            glyph: self.session.glyph_name.clone(),
            before: None,
            working: self.review_working_drawing(),
            left_caption: "Before",
            right_caption: "Working",
            proposal_task: None,
            proposal_glyph_count: 0,
            can_apply_glyph: false,
            message: None,
        };
        // Checkpoint one reviews editable masters only. Do not disguise a master drawing as
        // an interpolated instance or compare its proposal with another axis location.
        if !self.on_active_master() {
            result.working = ReviewDrawing {
                outline: Arc::new(BezPath::new()),
                advance: 0.0,
            };
            result.message = Some("Return to the active master to compare drawings".into());
            return result;
        }
        if let Some(task) = &self.ai_tools.ai.preview_task {
            let summary =
                self.ai_tools.ai.proposals.iter().find(|proposal| {
                    proposal.task == *task && proposal.glyphs.contains(&result.glyph)
                });
            let Some((summary, outline)) =
                summary.zip(self.model_proposal_outline(task, &result.glyph))
            else {
                result.message = Some(
                    "The selected proposal is unavailable for this glyph or has become stale"
                        .into(),
                );
                return result;
            };
            let advance = self
                .model_proposal_advance(task, &result.glyph)
                .unwrap_or(result.working.advance);
            result.before = Some(result.working);
            result.working = ReviewDrawing {
                outline: Arc::new(outline),
                advance,
            };
            result.left_caption = "Working";
            result.right_caption = "Proposal";
            result.proposal_task = Some(task.clone());
            result.proposal_glyph_count = summary.glyphs.len();
            match self.review_proposal_eligibility(task, &result.glyph) {
                Ok(()) => result.can_apply_glyph = true,
                Err(message) => result.message = Some(message),
            }
            return result;
        }
        if let Some(reference) = &self.review.reference_binary {
            result.left_caption = "Reference";
            if let Some(drawing) = self.review_before_drawing() {
                result.before = Some(drawing);
            } else {
                result.message = Some(format!(
                    "{} is not present in {}",
                    result.glyph, reference.label
                ));
            }
        } else if let Some(drawing) = self.review_before_drawing() {
            result.before = Some(drawing);
        } else {
            result.message =
                Some("Return to editing and reopen Proof to capture Before for this glyph".into());
        }
        result
    }

    /// Apply only the glyph actually displayed, retaining its pre-apply drawing for comparison.
    pub(crate) fn apply_review_glyph(&mut self) {
        if self.review.agent_vision {
            return;
        }
        let comparison = self.review_comparison();
        if !comparison.can_apply_glyph {
            self.note = comparison
                .message
                .unwrap_or_else(|| "Choose a proposal for this glyph before applying".into());
            return;
        }
        let Some(task) = comparison.proposal_task else {
            return;
        };
        let before = self.capture_review_before();
        let revision = self.font.project.document_revision();
        self.install_proposal(&task, Some(vec![comparison.glyph]));
        if self.font.project.document_revision() != revision {
            self.review.baseline = before;
            self.review.show_before = false;
        } else if self
            .ai_tools
            .ai
            .proposals
            .iter()
            .any(|proposal| proposal.task == task)
        {
            // The installer rechecks eligibility. A failed attempt must not erase the earlier
            // pinned Before or dismiss the proposal the designer was inspecting.
            self.ai_tools.ai.preview_task = Some(task);
        }
    }
}

/// The mark of a draft that the designer has not graded.
const DRAFT_MARK: &str = "purple";

impl Workspace {
    /// The glyphs of the active master with the draft mark, in glyph order.
    fn draft_indices(&self) -> Vec<usize> {
        self.font
            .glyphs
            .iter()
            .enumerate()
            .filter(|(_, glyph)| glyph.mark.as_deref() == Some(DRAFT_MARK))
            .map(|(index, _)| index)
            .collect()
    }

    /// How many drafts wait in the active master, for the status line.
    fn draft_note(&self) -> String {
        let master = self.font.master_name(self.font.active());
        match self.draft_indices().len() {
            0 => format!("No drafts left in {master}"),
            1 => format!("1 draft left in {master}"),
            count => format!("{count} drafts left in {master}"),
        }
    }

    /// Open the next or the previous draft of the review queue, from the open glyph.
    /// The queue wraps around. The open glyph stays when no other draft exists.
    pub(crate) fn step_draft(&mut self, forward: bool) {
        let drafts = self.draft_indices();
        let current = self.font.index_of(&self.session.glyph_name);
        let next = match (current, forward) {
            (Some(current), true) => drafts
                .iter()
                .find(|index| **index > current)
                .or_else(|| drafts.first()),
            (Some(current), false) => drafts
                .iter()
                .rev()
                .find(|index| **index < current)
                .or_else(|| drafts.last()),
            (None, _) => drafts.first(),
        }
        .copied()
        .filter(|index| Some(*index) != current);
        if let Some(index) = next {
            let proof = self.preview.proof_view;
            self.open_glyph(index);
            if proof && !self.preview.proof_view {
                self.toggle_proof_view();
            } else if proof {
                // The comparison belongs to the glyph that is now open.
                self.review.baseline = self.capture_review_before();
            }
        }
        self.note = self.draft_note();
    }

    /// Give the open glyph a grade in the active master, then open the next draft.
    pub(crate) fn grade_draft(&mut self, label: &str) {
        let current = self.font.index_of(&self.session.glyph_name);
        self.set_mark(Some(label.into()));
        if let Some(index) = current {
            self.refresh_glyph_entry(index);
        }
        self.step_draft(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> Workspace {
        let mut app = Workspace::untitled().expect("a new font opens");
        app.preview.proof_view = false;
        let index = app.font.index_of("A").expect("Latin Core contains A");
        app.open_glyph(index);
        app
    }

    #[test]
    fn before_stays_pinned_across_edits_and_reopening() {
        let mut app = workspace();
        let original = app.session.advance();
        app.toggle_proof_view();
        Arc::make_mut(&mut app.session).set_advance(original + 80.0);
        let comparison = app.review_comparison();
        assert_eq!(comparison.before.unwrap().advance, original);
        assert_eq!(comparison.working.advance, original + 80.0);
        app.toggle_proof_view();
        app.toggle_proof_view();
        assert_eq!(app.review_comparison().before.unwrap().advance, original);
        app.pin_review_before();
        assert_eq!(
            app.review_comparison().before.unwrap().advance,
            original + 80.0
        );
    }

    #[test]
    fn reopening_review_on_another_glyph_starts_a_new_comparison() {
        let mut app = workspace();
        app.toggle_proof_view();
        app.toggle_proof_view();
        app.open_glyph(app.font.index_of("B").unwrap());
        let before = app.session.advance();
        app.toggle_proof_view();
        Arc::make_mut(&mut app.session).set_advance(before + 40.0);
        app.toggle_review_revision();
        app.show_review_revision(true);
        assert_eq!(app.review.mode, ReviewMode::Compare);
        assert!(!app.review.show_before);
        app.select_review_mode(ReviewMode::Toggle);
        app.toggle_review_revision();
        assert!(app.review.show_before);
        assert_eq!(app.review_comparison().before.unwrap().advance, before);
        app.select_review_mode(ReviewMode::Toggle);
        assert!(
            app.review.show_before,
            "mode selection does not flip revisions"
        );
        app.toggle_review_revision();
        assert!(!app.review.show_before);
        assert_eq!(app.review_comparison().working.advance, before + 40.0);
    }

    #[test]
    fn before_never_crosses_glyph_source_or_document_identity() {
        let mut app = workspace();
        app.pin_review_before();
        let original = app.review.baseline.clone().unwrap();
        let next = app.font.index_of("B").unwrap();
        app.open_glyph(next);
        assert!(app.review_comparison().before.is_none());
        app.open_glyph(app.font.index_of("A").unwrap());
        assert!(app.review_comparison().before.is_some());
        app.review.baseline.as_mut().unwrap().identity.source = SourceId(usize::MAX);
        assert!(app.review_comparison().before.is_none());
        app.review.baseline = Some(original);
        app.document_id += 1;
        assert!(app.review_comparison().before.is_none());
    }

    #[cfg(unix)]
    fn propose(app: &mut Workspace, task: &str, glyphs: &[&str], delta: f64) {
        use runebender::automation::agent::ToolCall;
        let source = app.font.project.source_id(app.font.active()).unwrap();
        let edits: Vec<_> = glyphs
            .iter()
            .map(|glyph| {
                let read = app.call_live(&ToolCall {
                    name: "read_glyph".into(),
                    arguments: serde_json::json!({"glyph": glyph, "source": source.0}),
                });
                serde_json::json!({"glyph": glyph, "expected_revision": read["revision"],
                "operations": [{"op": "adjust_width", "delta": delta}]})
            })
            .collect();
        let reply = app.call_live(&ToolCall {
            name: "propose_edits".into(),
            arguments: serde_json::json!({"source": source.0, "task": task,
                "reason": "proof review regression test", "edits": edits}),
        });
        assert_eq!(reply["ok"], true, "{reply}");
        app.refresh_proposals();
    }

    #[cfg(unix)]
    #[test]
    fn spacing_review_shows_the_requested_words_without_installing_the_proposal() {
        let mut app = workspace();
        propose(&mut app, "spacing", &["A"], 40.0);
        let revision = app.font.project.document_revision();
        let width = app.session.advance();
        assert!(
            app.open_spacing_review("spacing", &["other".into()])
                .is_err()
        );
        assert!(!app.preview.proof_view);
        assert_eq!(app.review.mode, ReviewMode::Compare);
        app.open_spacing_review("spacing", &["Atlas".into(), "Avenue".into()])
            .unwrap();
        assert!(app.preview.proof_view);
        assert_eq!(app.review.mode, ReviewMode::Text);
        assert_eq!(app.review_sample_text(), "Atlas Avenue");
        let comparison = app.review_comparison();
        assert_eq!(comparison.before.unwrap().advance, width);
        assert_eq!(comparison.working.advance, width + 40.0);
        assert!(comparison.can_apply_glyph);
        assert_eq!(app.font.project.document_revision(), revision);
    }

    #[cfg(unix)]
    #[test]
    fn comparison_uses_only_the_explicitly_selected_proposal() {
        let mut app = workspace();
        let original = app.session.advance();
        app.pin_review_before();
        propose(&mut app, "first", &["A"], 20.0);
        propose(&mut app, "second", &["A"], 60.0);
        app.ai_tools.ai.preview_task = None;
        assert!(app.review_comparison().proposal_task.is_none());
        app.select_review_proposal(Some("first".into()));
        let comparison = app.review_comparison();
        assert_eq!(comparison.proposal_task.as_deref(), Some("first"));
        assert_eq!(comparison.before.unwrap().advance, original);
        assert_eq!(comparison.working.advance, original + 20.0);
        app.select_review_proposal(Some("second".into()));
        assert_eq!(app.review_comparison().working.advance, original + 60.0);
    }

    #[cfg(unix)]
    #[test]
    fn proposal_triage_reuses_guarded_apply_and_discard_and_qa_leaves_foreground_alone() {
        use crate::application::command::AppAction;

        let mut app = workspace();
        let original = app.session.advance();
        app.jobs.qa.settings.profile = QaProfile::Preflight;
        propose(&mut app, "first", &["A"], 20.0);
        propose(&mut app, "second", &["B"], 40.0);
        app.toggle_proof_view();
        app.dispatch(AppAction::NextReviewProposal);
        assert_eq!(app.active_review_task(), Some("first"));
        let revision = app.font.project.document_revision();
        let badge = app.review_qa_badge(&app.review_comparison()).unwrap();
        assert_eq!(badge, "QA · 0 fixed · 0 regressed");
        assert_eq!(app.font.project.document_revision(), revision);
        assert_eq!(app.session.advance(), original);

        app.review.agent_vision = true;
        assert!(app.active_review_task().is_none());
        app.dispatch(AppAction::AcceptReviewProposal);
        app.dispatch(AppAction::RejectReviewProposal);
        app.dispatch(AppAction::NextReviewProposal);
        assert_eq!(app.font.project.document_revision(), revision);
        assert_eq!(app.session.glyph_name, "A");
        assert_eq!(app.ai_tools.ai.preview_task.as_deref(), Some("first"));
        app.select_review_mode(ReviewMode::Compare);
        assert!(!app.review.agent_vision);

        app.dispatch(AppAction::AcceptReviewProposal);
        assert_eq!(app.session.advance(), original + 20.0);
        app.dispatch(AppAction::NextReviewProposal);
        assert_eq!(app.session.glyph_name, "B");
        assert_eq!(app.active_review_task(), Some("second"));
        let b_width = app.session.advance();
        app.dispatch(AppAction::RejectReviewProposal);
        assert_eq!(app.session.advance(), b_width);
        assert!(app.ai_tools.ai.proposals.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn stale_persisted_proposal_cannot_replace_before_or_dismiss_selection() {
        let mut app = workspace();
        let before = app.session.advance();
        app.pin_review_before();
        propose(&mut app, "stale", &["A"], 20.0);
        app.select_review_proposal(Some("stale".into()));
        let address = app.font.active_layer_address("A").unwrap();
        app.font
            .project
            .edit_document_layer(&address.glyph, &address.layer, |draft| {
                draft.set_width(before + 80.0)?;
                Ok(())
            })
            .unwrap();
        app.after_font_change(&["A".into()]);
        let comparison = app.review_comparison();
        assert!(!comparison.can_apply_glyph);
        assert!(comparison.message.unwrap().contains("stale proposal"));
        let revision = app.font.project.document_revision();
        app.apply_review_glyph();
        assert_eq!(app.font.project.document_revision(), revision);
        assert_eq!(app.ai_tools.ai.preview_task.as_deref(), Some("stale"));
        assert_eq!(
            app.review.baseline.as_ref().unwrap().drawing.advance,
            before
        );
        assert_eq!(app.session.advance(), before + 80.0);
        assert!(app.ai_tools.ai.installed_order.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn applying_a_review_changes_only_the_visible_glyph() {
        let mut app = workspace();
        let original_a = app.session.advance();
        let original_b = app.font.glyphs[app.font.index_of("B").unwrap()].advance;
        propose(&mut app, "pair", &["A", "B"], 20.0);
        app.select_review_proposal(Some("pair".into()));
        assert_eq!(app.review_comparison().proposal_glyph_count, 2);
        app.apply_review_glyph();
        assert_eq!(app.session.advance(), original_a + 20.0);
        assert_eq!(
            app.font.glyphs[app.font.index_of("B").unwrap()].advance,
            original_b
        );
        assert_eq!(app.review_comparison().before.unwrap().advance, original_a);
        assert_eq!(app.ai_tools.ai.proposals[0].glyphs, vec!["B"]);
    }

    /// Mark the named glyphs as drafts in the active master.
    fn drafts(app: &mut Workspace, names: &[&str]) {
        for name in names {
            let index = app.font.index_of(name).unwrap();
            app.open_glyph(index);
            app.set_mark(Some(DRAFT_MARK.into()));
            app.refresh_glyph_entry(index);
        }
    }

    #[test]
    fn a_grade_marks_the_open_draft_and_opens_the_next_one() {
        let mut app = workspace();
        drafts(&mut app, &["A", "C", "E"]);
        app.open_glyph(app.font.index_of("A").unwrap());
        app.toggle_proof_view();
        app.grade_draft("yellow");
        let graded = app.font.index_of("A").unwrap();
        assert_eq!(app.font.glyphs[graded].mark.as_deref(), Some("yellow"));
        assert_eq!(app.session.glyph_name, "C");
        assert!(app.preview.proof_view, "the proof page stays open");
        assert_eq!(app.review_comparison().glyph, "C");
        assert!(app.note.starts_with("2 drafts left"), "{}", app.note);
    }

    #[test]
    fn the_queue_steps_both_ways_and_ends() {
        let mut app = workspace();
        drafts(&mut app, &["A", "C"]);
        app.open_glyph(app.font.index_of("A").unwrap());
        app.step_draft(true);
        assert_eq!(app.session.glyph_name, "C");
        app.step_draft(true);
        assert_eq!(app.session.glyph_name, "A", "the queue wraps");
        app.step_draft(false);
        assert_eq!(app.session.glyph_name, "C");
        app.grade_draft("green");
        assert_eq!(app.session.glyph_name, "A");
        app.grade_draft("red");
        assert_eq!(
            app.session.glyph_name, "A",
            "the last graded glyph stays open"
        );
        assert!(app.note.starts_with("No drafts left"), "{}", app.note);
    }

    #[test]
    fn reference_binary_diff_detects_edits_draws_reference_and_clears() {
        use masonry::kurbo::{Shape as _, Vec2};

        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/core/Core.designspace");
        let mut app = Workspace::open(&fixture).expect("Core.designspace opens");
        let compiled = app
            .font
            .project
            .compile()
            .expect("Core.designspace compiles to TTF");
        let reference_bytes = compiled.bytes.as_ref().clone();

        app.open_glyph(app.font.index_of("A").expect("Core contains A"));
        app.pin_review_before();
        let original_advance = app.session.advance();
        let original_bbox = app.session.outline_arc().bounding_box();

        app.load_reference_binary_diff_bytes("Core-Ref.ttf".into(), reference_bytes)
            .expect("reference binary loads");
        assert_eq!(app.reference_binary_label(), Some("Core-Ref.ttf"));

        let identical = app
            .reference_binary_diff_report()
            .expect("diff report available before edits");
        assert!(
            identical.is_identical(),
            "unedited font should match reference binary: {}",
            identical.summary_line()
        );

        let address = app
            .font
            .active_layer_address("A")
            .expect("active layer for A");
        let first_point = app
            .font
            .project
            .document_layer("A", &address.layer)
            .expect("A layer exists")
            .contours()
            .next()
            .expect("A has a contour")
            .points()
            .next()
            .expect("contour has a point");
        let (point_id, point_pos) = (first_point.id(), first_point.position());

        app.font
            .project
            .edit_document_layer("A", &address.layer, |draft| {
                draft.set_width(original_advance + 50.0)?;
                draft.set_point_position(point_id, point_pos + Vec2::new(20.0, 0.0))?;
                Ok(())
            })
            .expect("edit A width and outline");
        app.after_font_change(&["A".into()]);

        let report = app
            .reference_binary_diff_report()
            .expect("diff report updates after edit");
        assert!(
            report
                .width_diffs
                .iter()
                .any(|diff| diff.glyph == "A" && (diff.delta - 50.0).abs() < 1e-2),
            "expected A width diff of +50, got {:?}",
            report.width_diffs
        );
        assert!(
            report.outline_diffs.iter().any(|diff| diff.glyph == "A"),
            "expected A in outline_diffs, got {:?}",
            report.outline_diffs
        );

        let reference_drawing = app
            .reference_binary_drawing_for_glyph("A")
            .expect("reference drawing for A");
        assert!(
            (reference_drawing.advance - original_advance).abs() < 1e-2,
            "reference advance should match original {original_advance}, got {}",
            reference_drawing.advance
        );
        assert!(
            !reference_drawing.outline.elements().is_empty(),
            "reference outline should be non-empty"
        );
        let ref_bbox = reference_drawing.outline.bounding_box();
        assert!(
            (ref_bbox.x0 - original_bbox.x0).abs() < 1.0
                && (ref_bbox.x1 - original_bbox.x1).abs() < 1.0,
            "reference outline bounds {ref_bbox:?} should match original {original_bbox:?}"
        );

        let comparison = app.review_comparison();
        assert_eq!(comparison.left_caption, "Reference");
        assert!(
            (comparison.before.expect("reference before drawing").advance - original_advance).abs()
                < 1e-2
        );

        app.clear_reference_binary_diff();
        assert!(app.reference_binary_label().is_none());
        assert!(app.reference_binary_diff_report().is_none());
        assert_eq!(app.review_comparison().left_caption, "Before");
    }
}
