// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Live browser host for the same desktop Xilem/Masonry widget tree.
//! DOM input is delivered to Masonry; every frame comes from its retained scene.
mod access;
#[cfg(feature = "gpu")]
mod gpu;

use crate::application::design::theme::Palette;
use crate::application::services::font_worker;
use crate::application::state::font_model::FontModel;
use crate::application::state::workspace::{AppState, Mode, Workspace};
use crate::application::views::UI_FONT;
use crate::application::views::render::root_logic;
use masonry::app::{
    RenderRoot, RenderRootOptions, RenderRootSignal, VisualLayerKind, WindowSizePolicy,
};
use masonry::core::{Ime, ScrollDelta};
use masonry::core::{TextEvent, WindowEvent};
use masonry::dpi::{PhysicalPosition, PhysicalSize};
use masonry::imaging::{
    Painter, RgbaImage,
    record::{Scene, replay_transformed},
    render::{ImageBufferTarget, ImageRenderer},
};
use masonry::ui_events::{
    keyboard::{Code, Key, KeyState, KeyboardEvent, Modifiers, NamedKey},
    pointer::*,
};
use runebender::font::persistence::memory::{
    MemoryBookkeeping, MemoryRecovery, MemorySave, memory_save_as_files, memory_save_files,
    open_memory_project,
};
use runebender::font::project::Project;
use std::{
    cell::{Cell, RefCell},
    io::{Cursor, Write},
    rc::Rc,
    sync::Arc,
};
use wasm_bindgen::prelude::*;

thread_local! {
    /// The file command the page must carry out next: "open", "save" or "save-as".
    static HOST_REQUEST: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// Compile the immutable font snapshot in a dedicated browser worker.
#[wasm_bindgen]
#[expect(unreachable_pub, reason = "exported to JavaScript by wasm-bindgen")]
pub fn compile_export(snapshot: &[u8], operation: &str) -> Result<Vec<u8>, JsError> {
    let font = serde_json::from_slice(snapshot)?;
    use runebender::font::compiler::{CompiledFont, ExportCompileOptions};
    let compiled = match operation {
        "preview" => CompiledFont::build(font),
        "ttf" | "woff2" => CompiledFont::export(font, ExportCompileOptions::default()),
        _ => return Err(JsError::new("Unknown font compiler operation")),
    }
    .map_err(|error| JsError::new(error.message()))?;
    if operation == "woff2" {
        return compiled
            .woff2_bytes()
            .map_err(|error| JsError::new(error.message()));
    }
    Ok(Arc::unwrap_or_clone(compiled.bytes))
}

/// Compile and check an immutable source snapshot in the browser's module worker.
/// Returns a `BrowserQaStage` so `export-worker.js` can lazily load `runebender_qa_worker.wasm`
/// only when a Fontspector profile is requested.
#[wasm_bindgen]
#[expect(unreachable_pub, reason = "exported to JavaScript by wasm-bindgen")]
pub fn check_google_fonts(snapshot: &[u8]) -> Result<Vec<u8>, JsError> {
    let input: runebender::analysis::google_fonts::QaInput = serde_json::from_slice(snapshot)?;
    let stage = input.run_for_browser_worker();
    Ok(serde_json::to_vec(&stage)?)
}

/// Merge findings from the lazy-loaded Fontspector worker back into the QA report,
/// remapping production glyph names to source glyph names.
#[wasm_bindgen]
#[expect(unreachable_pub, reason = "exported to JavaScript by wasm-bindgen")]
pub fn finish_google_fonts_qa(
    stage_bytes: &[u8],
    findings_bytes: Option<Vec<u8>>,
    fontspector_error: Option<String>,
) -> Result<Vec<u8>, JsError> {
    use runebender::analysis::google_fonts::BrowserQaStage;

    let stage: BrowserQaStage = serde_json::from_slice(stage_bytes)?;
    let result = match fontspector_error {
        Some(error) => Err(error),
        None => Ok(findings_bytes
            .as_deref()
            .map(serde_json::from_slice)
            .transpose()?),
    };
    Ok(serde_json::to_vec(&stage.finish(result))?)
}
use xilem::WidgetView;
use xilem::core::ViewPathTracker;
use xilem::core::{DynMessage, MessageCtx, ProxyError, RawProxy, SendMessage, ViewId};
use xilem::view::sized_box;

#[derive(Debug)]
struct BrowserProxy;
impl RawProxy for BrowserProxy {
    fn send_message(&self, _: Arc<[ViewId]>, _: SendMessage) -> Result<(), ProxyError> {
        Ok(())
    }
    fn dyn_debug(&self) -> &dyn std::fmt::Debug {
        self
    }
}

fn start_preview(snapshot: Vec<u8>, job: runebender::font::compiler::PreviewJob) {
    wasm_bindgen_futures::spawn_local(async move {
        job.finish_worker(font_worker::compile_specimen(snapshot).await);
        font_worker::preview_finished();
    });
}

fn demo_state() -> Result<(AppState, MemoryBookkeeping), String> {
    let files = parse_demo_bundle(include_bytes!("../../../web/target/demo.bundle"))
        .map_err(|error| format!("could not read the bundled Virtua Grotesk files: {error}"))?;
    let opened = open_memory_project(None, &files)
        .map_err(|error| format!("could not open the bundled Virtua Grotesk: {error}"))?;
    opened.project.set_preview_worker(start_preview);
    let mut workspace = Workspace::from_model(FontModel::from_project(opened.project))?;
    if crate::application::controller::features::graph::VIEW_ENABLED {
        // The experimental view opens with an editable example graph in memory.
        workspace.new_graph_file();
        let graph = serde_json::from_str(include_str!("../../../web/runtime/demo.graph.json"))
            .map_err(|error| format!("could not read the example graph: {error}"))?;
        workspace.graph_changed(graph);
        let graph = workspace
            .graph
            .open
            .as_mut()
            .ok_or("could not open the example graph")?;
        graph.path = "example.graph.json".into();
        workspace.mode = Mode::Overview;
    }
    workspace.note = "Browser session — Save As to keep an editable copy".into();
    let app = AppState {
        welcome_palette: workspace.palette.clone(),
        standard: workspace.standard,
        standard_overridden: false,
        workspace: Some(workspace),
        notice: None,
        running: true,
    };
    Ok((app, opened.bookkeeping))
}

trait BrowserApp {
    fn pointer(&mut self, event: PointerEvent);
    fn key(&mut self, down: bool, key: &str, code: &str, modifiers: u8, repeat: bool);
    fn resize(&mut self, width: u32, height: u32, scale: f64);
    fn advance_animation(&mut self, elapsed_ms: f64) -> bool;
    fn scene(&mut self, elapsed_ms: f64) -> Scene;
    fn dimensions(&self) -> (u32, u32);
    fn state(&self) -> Result<String, String>;
    fn feedback(&mut self) -> String;
    fn access_action(&mut self, id: &str, kind: &str, anchor: usize, focus: usize);
    fn text(&mut self, kind: u8, text: String);
    fn focus(&mut self, focused: bool);
    fn open_bundle(&mut self, ufo_name: Option<String>, bundle: &[u8]) -> String;
    fn save_bundle(&mut self, into_new_folder: bool) -> Vec<u8>;
    fn source_zip(&mut self) -> Vec<u8>;
    fn recovery_bundle(&mut self) -> Result<Vec<u8>, String>;
    fn recovery_revision(&self) -> Option<u64>;
    fn recovery_delta(&self, since: u64) -> Result<Option<Vec<u8>>, String>;
    fn restore_draft(&mut self, master: usize, features: Option<String>);
    fn host_result(&mut self, kind: &str, ok: bool, message: &str);
}

/// Unpack the deflated solid demo archive embedded for the browser opening demo.
fn parse_demo_bundle(bundle: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    use std::io::Read as _;
    let mut archive = zip::ZipArchive::new(Cursor::new(bundle))
        .map_err(|error| format!("demo archive: {error}"))?;
    let mut entry = archive
        .by_name("demo.bundle")
        .map_err(|error| format!("demo archive entry: {error}"))?;
    let mut raw = Vec::with_capacity(usize::try_from(entry.size()).unwrap_or(0));
    entry
        .read_to_end(&mut raw)
        .map_err(|error| format!("demo archive read: {error}"))?;
    parse_bundle(&raw)
}

/// Split a host bundle: a little-endian length, a JSON manifest of `[path, offset, length]`
/// entries, then the file bytes.
fn parse_bundle(bundle: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let header = bundle.get(..4).ok_or("bundle is too short")?;
    let length = u32::from_le_bytes(header.try_into().expect("four bytes")) as usize;
    let manifest = bundle
        .get(4..4 + length)
        .ok_or("bundle manifest is truncated")?;
    let entries: Vec<(String, usize, usize)> =
        serde_json::from_slice(manifest).map_err(|error| format!("bundle manifest: {error}"))?;
    let data = &bundle[4 + length..];
    entries
        .into_iter()
        .map(|(path, offset, size)| {
            let bytes = data
                .get(offset..offset + size)
                .ok_or_else(|| format!("{path}: bytes lie outside the bundle"))?;
            Ok((path, bytes.to_vec()))
        })
        .collect()
}

/// Pack files for the page: the manifest lists `files` as `[path, offset, length]` and
/// `prune`, directories whose unlisted `.glif` files are stale.
fn build_bundle(files: &[(String, Vec<u8>)], prune: &[String]) -> Vec<u8> {
    let mut offset = 0;
    let entries: Vec<serde_json::Value> = files
        .iter()
        .map(|(path, bytes)| {
            let entry = serde_json::json!([path, offset, bytes.len()]);
            offset += bytes.len();
            entry
        })
        .collect();
    let manifest = serde_json::json!({"files": entries, "prune": prune}).to_string();
    let mut bundle = Vec::with_capacity(4 + manifest.len() + offset);
    let header = u32::try_from(manifest.len()).expect("a save manifest is far below 4 GiB");
    bundle.extend_from_slice(&header.to_le_bytes());
    bundle.extend_from_slice(manifest.as_bytes());
    for (_, bytes) in files {
        bundle.extend_from_slice(bytes);
    }
    bundle
}

/// Archive the same full source tree that Save As writes to a directory.
fn zip_sources(save: MemorySave) -> zip::result::ZipResult<Vec<u8>> {
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .compression_level(Some(1));
    for (path, bytes) in save.files {
        archive.start_file(path, options)?;
        archive.write_all(&bytes)?;
    }
    Ok(archive.finish()?.into_inner())
}

/// Open a UFO, designspace, or `.lilufo` / `.lilufo.json` bundle in memory.
fn open_browser_bundle(
    ufo_name: Option<&str>,
    files: &[(String, Vec<u8>)],
) -> Result<(Project, MemoryBookkeeping, Option<String>), String> {
    let explicit_lilufo = ufo_name.is_some_and(|name| {
        let lower = name.to_ascii_lowercase();
        lower.ends_with(".lilufo")
            || lower.ends_with(".lilufo.json")
            || lower.ends_with(".lilufo.jsonl")
    });
    let memory_root = if explicit_lilufo { None } else { ufo_name };
    match open_memory_project(memory_root, files) {
        Ok(opened) => Ok((opened.project, opened.bookkeeping, None)),
        Err(memory_error) => {
            if ufo_name.is_none() || explicit_lilufo {
                let mut lilufo_jsons: Vec<(&str, &[u8])> = files
                    .iter()
                    .filter_map(|(path, bytes)| {
                        (!path.contains('/') && path.to_ascii_lowercase().ends_with(".lilufo.json"))
                            .then_some((path.as_str(), bytes.as_slice()))
                    })
                    .collect();
                lilufo_jsons.sort_unstable_by_key(|(path, _)| *path);
                match lilufo_jsons.as_slice() {
                    [(path, bytes)] => {
                        let text = std::str::from_utf8(bytes)
                            .map_err(|error| format!("{path}: {error}"))?;
                        let (project, _) = runebender::formats::lilufo::open_lilufo_json_str(text)?;
                        return Ok((
                            project,
                            MemoryBookkeeping::default(),
                            Some((*path).to_owned()),
                        ));
                    }
                    [] => {}
                    _ => {
                        return Err(
                            "this folder holds more than one .lilufo.json file; open one font instead"
                                .into(),
                        );
                    }
                }
            }
            Err(memory_error)
        }
    }
}

/// The snapshot the page is writing. Only a completed write establishes its destination.
struct PendingSave {
    revision: u64,
    full_copy: bool,
}

struct Host<V: WidgetView<AppState, Widget: Sized>, F> {
    app: AppState,
    view: V,
    view_state: V::ViewState,
    ctx: xilem::ViewCtx,
    logic: F,
    root: RenderRoot,
    signals: Rc<RefCell<Vec<RenderRootSignal>>>,
    width: u32,
    height: u32,
    scale: f64,
    dirty: bool,
    primary_modifier: Modifiers,
    accessibility: access::Accessibility,
    ime_active: bool,
    ime_position: [f64; 2],
    clipboard: Option<String>,
    painted_palette: Arc<Palette>,
    /// Original source files and paths for editable copies and subsequent saves.
    bookkeeping: MemoryBookkeeping,
    recovery: MemoryRecovery,
    /// The folder's own name when the user opened a UFO directory itself.
    ufo_root: Option<String>,
    pending_save: Option<PendingSave>,
}
impl<V, F> Host<V, F>
where
    V: WidgetView<AppState, Widget: Sized> + 'static,
    F: Fn(&mut AppState) -> V + 'static,
{
    /// Replace the workspace with `project`, keeping the chosen theme.
    fn install_project(
        &mut self,
        project: Project,
        label: &str,
        project_files: &[(String, Vec<u8>)],
    ) -> Result<(), String> {
        project.set_preview_worker(start_preview);
        let mut workspace = Workspace::from_model(FontModel::from_project(project))?;
        workspace
            .review
            .reading
            .references
            .load_project_files(project_files);
        workspace
            .preview
            .proof_samples
            .load_project_files(project_files);
        workspace.note = format!("Opened {label}");
        self.app.install_workspace(workspace);
        self.rebuild();
        self.dirty = true;
        Ok(())
    }
    fn set_note(&mut self, note: String) {
        if let Some(workspace) = self.app.workspace.as_mut() {
            workspace.note = note;
        }
        self.rebuild();
        self.dirty = true;
    }
    fn encode_save(&self, full_copy: bool) -> Result<MemorySave, String> {
        let workspace = self.app.workspace.as_ref().ok_or("no open font")?;
        if full_copy {
            memory_save_as_files(&workspace.font.project, &self.bookkeeping)
        } else {
            memory_save_files(&workspace.font.project, &self.bookkeeping)
        }
    }

    fn begin_save(&mut self, full_copy: bool) -> Option<MemorySave> {
        self.pending_save = None;
        let workspace = self.app.workspace.as_ref()?;
        if workspace.inspector.features_edited {
            self.set_note("Apply or Revert feature edits before saving".into());
            return None;
        }
        let revision = workspace.font.project.document_revision();
        match self.encode_save(full_copy) {
            Ok(save) => {
                self.pending_save = Some(PendingSave {
                    revision,
                    full_copy,
                });
                Some(save)
            }
            Err(error) => {
                self.set_note(format!("Save failed: {error}"));
                None
            }
        }
    }
    fn rebuild(&mut self) {
        let next = (self.logic)(&mut self.app);
        self.root.edit_base_layer(|mut widget| {
            next.rebuild(
                &self.view,
                &mut self.view_state,
                &mut self.ctx,
                widget.downcast::<V::Widget>(),
                &mut self.app,
            );
        });
        // Match Xilem's native driver: global shortcuts still need the menu shell
        // when a pointer-operated panel control leaves no widget focused.
        fn menu_root(
            root: masonry::core::WidgetRef<'_, dyn masonry::core::Widget>,
        ) -> Option<masonry::core::WidgetId> {
            if root
                .downcast::<crate::application::widgets::menu_shell::MenuShell>()
                .is_some()
            {
                return Some(root.id());
            }
            root.children().into_iter().find_map(menu_root)
        }
        let fallback = menu_root(self.root.get_layer_root(0));
        self.root.set_focus_fallback(fallback);
        self.view = next;
    }
    fn drain(&mut self) {
        for _ in 0..100 {
            let pending = std::mem::take(&mut *self.signals.borrow_mut());
            if pending.is_empty() {
                break;
            }
            for signal in pending {
                match signal {
                    RenderRootSignal::Action(action, widget_id) => {
                        if let Some(path) = self.ctx.get_id_path(widget_id).cloned() {
                            let mut cx = MessageCtx::new(
                                std::mem::take(self.ctx.environment()),
                                path,
                                DynMessage(action),
                            );
                            self.root.edit_base_layer(|mut widget| {
                                let _ = self.view.message(
                                    &mut self.view_state,
                                    &mut cx,
                                    widget.downcast::<V::Widget>(),
                                    &mut self.app,
                                );
                            });
                            let (env, _, _) = cx.finish();
                            *self.ctx.environment() = env;
                            self.rebuild();
                        }
                    }
                    RenderRootSignal::NewLayer(_, widget, position) => {
                        self.root.add_layer(widget, position);
                    }
                    RenderRootSignal::RemoveLayer(id) => {
                        self.root.remove_layer(id);
                    }
                    RenderRootSignal::RepositionLayer(id, position) => {
                        self.root.reposition_layer(id, position);
                    }
                    RenderRootSignal::RequestRedraw => self.dirty = true,
                    RenderRootSignal::StartIme => self.ime_active = true,
                    RenderRootSignal::EndIme => self.ime_active = false,
                    RenderRootSignal::ImeMoved(pos, _) => self.ime_position = [pos.x, pos.y],
                    RenderRootSignal::ClipboardStore(text) => self.clipboard = Some(text),
                    _ => {}
                }
            }
        }
    }
}
fn modifiers(bits: u8) -> Modifiers {
    let mut m = Modifiers::empty();
    if bits & 1 != 0 {
        m.insert(Modifiers::SHIFT);
    }
    if bits & 2 != 0 {
        m.insert(Modifiers::CONTROL);
    }
    if bits & 4 != 0 {
        m.insert(Modifiers::ALT);
    }
    if bits & 8 != 0 {
        m.insert(Modifiers::META);
    }
    m
}
const MOUSE: PointerInfo = PointerInfo {
    pointer_id: Some(PointerId::PRIMARY),
    persistent_device_id: None,
    pointer_type: PointerType::Mouse,
};
impl<V, F> BrowserApp for Host<V, F>
where
    V: WidgetView<AppState, Widget: Sized> + 'static,
    F: Fn(&mut AppState) -> V + 'static,
{
    fn pointer(&mut self, event: PointerEvent) {
        self.root.handle_pointer_event(event);
        self.drain();
    }
    fn key(&mut self, down: bool, key: &str, code: &str, mods: u8, repeat: bool) {
        use crate::application::widgets::shortcuts::PickerKey;
        use std::str::FromStr;
        let modifiers = modifiers(mods);
        if down
            && let Some(command) = PickerKey::for_key(key, modifiers, self.primary_modifier)
            && command.handle(&mut self.root)
        {
            self.drain();
            return;
        }
        self.root
            .handle_text_event(TextEvent::Keyboard(KeyboardEvent {
                state: if down { KeyState::Down } else { KeyState::Up },
                key: Key::from_str(key).unwrap_or(Key::Named(NamedKey::Unidentified)),
                code: Code::from_str(code).unwrap_or(Code::Unidentified),
                modifiers,
                repeat,
                ..Default::default()
            }));
        self.drain();
    }
    fn resize(&mut self, width: u32, height: u32, scale: f64) {
        self.width = width;
        self.height = height;
        if self.scale != scale {
            self.scale = scale;
            self.root.handle_window_event(WindowEvent::Rescale(scale));
        }
        self.root
            .handle_window_event(WindowEvent::Resize(PhysicalSize::new(width, height)));
        self.drain();
    }
    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn advance_animation(&mut self, elapsed_ms: f64) -> bool {
        // Browser workspaces have no native notification pump.
        if elapsed_ms > 0.0
            && let Some(workspace) = self.app.workspace.as_mut()
            && (workspace.axis_preview.pending_visible || workspace.axis_preview.backfill_active)
        {
            workspace.pump_preview_cells();
            self.rebuild();
            self.dirty = true;
        }
        if elapsed_ms > 0.0 && self.root.needs_anim() {
            self.root.handle_window_event(WindowEvent::AnimFrame(
                std::time::Duration::from_secs_f64(elapsed_ms.clamp(0., 100.) / 1000.),
            ));
        }
        self.drain();
        self.dirty
    }

    fn scene(&mut self, elapsed_ms: f64) -> Scene {
        let palette = self.app.active_palette();
        if !Arc::ptr_eq(&self.painted_palette, palette) {
            self.root
                .set_default_properties(palette.widget_properties());
            // Canvas scene caches can also contain palette colors drawn directly by views.
            self.root
                .handle_window_event(WindowEvent::Rescale(self.scale));
            self.painted_palette = palette.clone();
        }
        self.advance_animation(elapsed_ms);
        self.dirty = false;
        let (layers, update) = self.root.redraw();
        if let Some(update) = update {
            self.accessibility.update(update);
        }
        let mut scene = Scene::new();
        Painter::new(&mut scene).fill_rect(
            kurbo::Rect::new(0., 0., self.width as f64, self.height as f64),
            self.app.background(),
        );
        for layer in &layers.layers {
            if let VisualLayerKind::Scene(s) = &layer.kind {
                replay_transformed(
                    s,
                    &mut scene,
                    kurbo::Affine::scale(self.scale) * layer.transform,
                );
            }
        }
        scene
    }
    fn access_action(&mut self, id: &str, kind: &str, anchor: usize, focus: usize) {
        if let Some(request) = self.accessibility.request(id, kind, anchor, focus) {
            // The DOM mirrors the last painted frame. A viewport change just after
            // Escape can still request a scroll to the removed palette field.
            // Both browser scroll requests are for the focused widget.
            if request.action == masonry::accesskit::Action::ScrollIntoView
                && !self.root.focused_widget().is_some_and(|widget| {
                    widget.to_raw() == request.target_node.0 && self.root.has_widget(widget)
                })
            {
                return;
            }
            self.root.handle_access_event(request);
            self.drain();
            self.dirty = true;
        }
    }
    fn feedback(&mut self) -> String {
        let workspace = self.app.workspace.as_ref();
        serde_json::json!({"cursor": self.root.cursor_icon().to_string(),
            "access": self.accessibility.take(self.scale),
            "dirty": self.dirty, "animate": self.root.needs_anim() || workspace.is_some_and(|w|
                w.axis_preview.pending_visible || w.axis_preview.backfill_active),
            "previewWaiting": workspace.is_some_and(|w| w.font.project.preview_pending()
                && w.font.project.preview_job().is_none()
                && !w.font.project.preview_hold().load(std::sync::atomic::Ordering::Relaxed)),
            "revision": workspace.filter(|w| w.modified).map(|w| w.font.project.document_revision()),
            "featureDraft": workspace.filter(|w| w.inspector.features_edited).map(|w| &w.inspector.features_buf),
            "master": workspace.map(|w| w.font.active()),
            "ime": self.ime_active, "imePosition": self.ime_position,
            "clipboard": self.clipboard.take(),
            "request": HOST_REQUEST.take()})
        .to_string()
    }
    fn open_bundle(&mut self, ufo_name: Option<String>, bundle: &[u8]) -> String {
        let opened =
            parse_bundle(bundle).and_then(|files| open_browser_bundle(ufo_name.as_deref(), &files));
        let (project, bookkeeping, explicit_label) = match opened {
            Ok(opened) => opened,
            Err(error) => {
                self.set_note(format!("Open failed: {error}"));
                return error;
            }
        };
        let label = explicit_label
            .or_else(|| {
                project
                    .export_source()
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "font".into());
        match self.install_project(project, &label, bookkeeping.project_files()) {
            Ok(()) => {
                self.bookkeeping = bookkeeping;
                self.recovery = MemoryRecovery::default();
                self.ufo_root = ufo_name.filter(|name| name.to_ascii_lowercase().ends_with(".ufo"));
                self.pending_save = None;
                String::new()
            }
            Err(error) => {
                self.set_note(format!("Open failed: {error}"));
                error
            }
        }
    }
    fn save_bundle(&mut self, into_new_folder: bool) -> Vec<u8> {
        let Some(save) = self.begin_save(into_new_folder) else {
            return Vec::new();
        };
        let mut files = save.files;
        let mut prune = save.glif_directories;
        if !into_new_folder && let Some(root) = &self.ufo_root {
            let prefix = format!("{root}/");
            let strip = |path: &mut String| {
                if let Some(rest) = path.strip_prefix(&prefix) {
                    *path = rest.to_owned();
                }
            };
            files.iter_mut().for_each(|(path, _)| strip(path));
            prune.iter_mut().for_each(strip);
        }
        build_bundle(&files, &prune)
    }
    fn source_zip(&mut self) -> Vec<u8> {
        let Some(save) = self.begin_save(true) else {
            return Vec::new();
        };
        match zip_sources(save) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.pending_save = None;
                self.set_note(format!("Could not create editable ZIP: {error}"));
                Vec::new()
            }
        }
    }
    fn host_result(&mut self, kind: &str, ok: bool, message: &str) {
        let note = match (kind, ok) {
            ("poll-preview", _) => {
                if let Some(workspace) = self.app.workspace.as_mut() {
                    workspace.finish_google_fonts_qa();
                }
                let Some(w) = &mut self.app.workspace else {
                    return;
                };
                if w.font.project.preview_pending() {
                    let _ = w.font.project.request_preview();
                }
                w.pump_preview_cells();
                // A pinned reading specimen can finish independently of the working font.
                self.rebuild();
                self.dirty = true;
                return;
            }
            ("export-finished", _) => {
                if let Some(workspace) = self.app.workspace.as_mut() {
                    workspace.export_pump();
                }
                self.rebuild();
                self.dirty = true;
                return;
            }
            ("recovery", false) => {
                format!("Local recovery unavailable: {message}. Save a source copy.")
            }
            ("download-denied", true) => {
                self.pending_save = None;
                format!("Folder write denied. Download started for {message}.")
            }
            ("download-copy", true) => {
                self.pending_save = None;
                format!("Download started for {message}")
            }
            ("save" | "download", true) => {
                let Some(pending) = self.pending_save.take() else {
                    return;
                };
                let Some(workspace) = self.app.workspace.as_mut() else {
                    return;
                };
                if kind == "save" && pending.full_copy {
                    // The new handle is the parent of the UFO written by Save As.
                    self.ufo_root = None;
                }
                if pending.revision == workspace.font.project.document_revision() {
                    workspace.font.project.mark_saved();
                    workspace.modified = workspace.inspector.features_edited;
                }
                let source = workspace.font.document_source();
                let label = source
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| source.display().to_string());
                if kind == "download" && workspace.modified {
                    format!("Download started for {message}. Newer edits still need saving.")
                } else if kind == "download" {
                    format!("Download started for {message}")
                } else if workspace.modified {
                    format!("Saved an earlier version of {label}. Newer edits still need saving.")
                } else {
                    format!("Saved {label}")
                }
            }
            ("save", false) => {
                self.pending_save = None;
                if message.is_empty() {
                    "Save cancelled".into()
                } else {
                    format!("Save failed: {message}")
                }
            }
            (_, false) if message.is_empty() => "Open cancelled".into(),
            (_, false) => format!("Open failed: {message}"),
            _ => return,
        };
        self.set_note(note);
    }
    fn recovery_bundle(&mut self) -> Result<Vec<u8>, String> {
        let workspace = self.app.workspace.as_ref().ok_or("no open font")?;
        let save = self
            .recovery
            .full(&workspace.font.project, &self.bookkeeping)?;
        Ok(build_bundle(&save.files, &save.glif_directories))
    }
    fn recovery_revision(&self) -> Option<u64> {
        self.app
            .workspace
            .as_ref()
            .map(|workspace| workspace.font.project.document_revision())
    }
    fn recovery_delta(&self, since: u64) -> Result<Option<Vec<u8>>, String> {
        let workspace = self.app.workspace.as_ref().ok_or("no open font")?;
        Ok(self
            .recovery
            .delta(&workspace.font.project, &self.bookkeeping, since)?
            .map(|patch| build_bundle(&patch.files, &[])))
    }
    fn restore_draft(&mut self, master: usize, features: Option<String>) {
        if let Some(workspace) = self.app.workspace.as_mut() {
            workspace.set_master(master);
            if let Some(features) = features {
                workspace.edit_features(features);
            }
            workspace.font.project.mark_sources_unsaved();
            workspace.modified = true;
        }
        self.set_note("Recovered a local checkpoint. Save to download editable sources.".into());
    }
    fn text(&mut self, kind: u8, text: String) {
        match kind {
            0 => {
                self.root.handle_text_event(TextEvent::ClipboardPaste(text));
            }
            1 => {
                let end = text.len();
                self.root
                    .handle_text_event(TextEvent::Ime(Ime::Preedit(text, Some((end, end)))));
            }
            2 => {
                self.root
                    .handle_text_event(TextEvent::Ime(Ime::Preedit(String::new(), None)));
                self.root
                    .handle_text_event(TextEvent::Ime(Ime::Commit(text)));
            }
            _ => {
                self.root.handle_text_event(TextEvent::Ime(Ime::Enabled));
            }
        }
        self.drain();
    }
    fn focus(&mut self, focused: bool) {
        self.root
            .handle_text_event(TextEvent::WindowFocusChange(focused));
        self.drain();
    }
    fn state(&self) -> Result<String, String> {
        let workspace = self
            .app
            .workspace
            .as_ref()
            .ok_or("the browser editor has no open font")?;
        let mode = match workspace.mode {
            Mode::Overview => "overview",
            Mode::FontInfo => "font-info",
            Mode::Editor(_) => "editor",
            Mode::Graph => "graph",
        };
        let interpolation = workspace
            .interpolation_is_active()
            .then(|| {
                workspace.interpolation_canvas().ok().map(|data| {
                    serde_json::json!({
                        "selected": data.selected,
                        "progress": workspace.interpolation.progress,
                        "interval": workspace.interpolation.interval,
                        "records": workspace.font.project.hoi_trajectories().ok(),
                        "comparison": data.comparison_status,
                        "preview_only": data.preview_only,
                    })
                })
            })
            .flatten();
        let points: Vec<_> = workspace
            .session
            .points()
            .into_iter()
            .map(|point| (point.point.x, point.point.y))
            .collect();
        Ok(serde_json::json!({
            "source": workspace.font.document_source().display().to_string(),
            "graph": workspace.graph.open.as_ref().map(|graph| &graph.graph),
            "simd": cfg!(target_feature="simd128"),
            "scale": self.scale,
            "mode": mode,
            "modified": workspace.modified,
            "tool": format!("{:?}", workspace.tool),
            "interpolation": interpolation,
            "glyph": workspace.session.glyph_name,
            "selected_points": workspace.selected_points(),
            "glyph_count": workspace.font.glyphs.len(),
            "note": workspace.note,
            "points": points,
            "zoom": workspace.session.viewport.zoom,
        })
        .to_string())
    }
}
fn create<V, F>(
    (mut app, bookkeeping): (AppState, MemoryBookkeeping),
    logic: F,
    width: u32,
    height: u32,
    scale: f64,
    use_super: bool,
) -> Result<Box<dyn BrowserApp>, JsError>
where
    V: WidgetView<AppState, Widget: Sized> + 'static,
    F: Fn(&mut AppState) -> V + 'static,
{
    let runtime = Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .build()
            .map_err(|error| {
                JsError::new(&format!("could not start the browser runtime: {error}"))
            })?,
    );
    let mut ctx = xilem::ViewCtx::new(Arc::new(BrowserProxy), runtime);
    let _ = crate::application::command::registry::USE_SUPER.set(use_super);
    let view = logic(&mut app);
    let (pod, view_state) = view.build(&mut ctx, &mut app);
    let signals = Rc::new(RefCell::new(Vec::new()));
    let sink = signals.clone();
    let mut root = RenderRoot::new(
        pod.new_widget.erased(),
        move |s| sink.borrow_mut().push(s),
        RenderRootOptions {
            default_properties: app.active_palette().widget_properties(),
            use_system_fonts: false,
            size_policy: WindowSizePolicy::User,
            size: PhysicalSize::new(width, height),
            scale_factor: scale,
            test_font: Some(xilem::Blob::new(Arc::new(UI_FONT))),
        },
    );
    root.handle_window_event(WindowEvent::EnableAccessTree);
    root.register_fonts(xilem::Blob::new(Arc::new(UI_FONT)));
    root.register_fonts(xilem::Blob::new(Arc::new(
        crate::application::views::UI_FONT_MEDIUM,
    )));
    let mut host = Host {
        scale,
        dirty: true,
        primary_modifier: if use_super {
            Modifiers::META
        } else {
            Modifiers::CONTROL
        },
        accessibility: access::Accessibility::default(),
        ime_active: false,
        ime_position: [0., 0.],
        clipboard: None,
        painted_palette: app.active_palette().clone(),
        bookkeeping,
        recovery: MemoryRecovery::default(),
        ufo_root: None,
        pending_save: None,
        app,
        view,
        view_state,
        ctx,
        logic,
        root,
        signals,
        width,
        height,
    };
    host.drain();
    host.rebuild();
    host.drain();
    Ok(Box::new(host))
}
#[wasm_bindgen]
#[expect(
    unnameable_types,
    missing_debug_implementations,
    reason = "this opaque handle is exported to JavaScript rather than as a Rust API"
)]
pub struct BrowserEditor {
    software: imaging_vello_cpu::VelloCpuRenderer,
    software_pixels: Option<RgbaImage>,
    host: Box<dyn BrowserApp>,
}
#[wasm_bindgen]
impl BrowserEditor {
    #[wasm_bindgen(constructor)]
    pub fn new(width: u32, height: u32, scale: f64, use_super: bool) -> Result<Self, JsError> {
        console_error_panic_hook::set_once();
        Ok(Self {
            software: imaging_vello_cpu::VelloCpuRenderer::new(1, 1),
            software_pixels: None,
            host: create(
                demo_state().map_err(|error| JsError::new(&error))?,
                |app| sized_box(root_logic(app)),
                width,
                height,
                scale,
                use_super,
            )?,
        })
    }
    pub fn pointer(&mut self, event: &web_sys::PointerEvent, kind: &str, count: u8, scale: f64) {
        use ui_events_web::pointer as dom;
        let mut event = match kind {
            "down" => dom::down_from_pointer_event(event, scale),
            "up" => dom::up_from_pointer_event(event, scale),
            "cancel" => dom::cancel_from_pointer_event(event),
            "leave" => dom::leave_from_pointer_event(event),
            _ => dom::move_from_pointer_event(
                event,
                &dom::Options {
                    scale_factor: scale,
                    collect_coalesced: true,
                    collect_predicted: false,
                },
            ),
        };
        if let PointerEvent::Down(button) | PointerEvent::Up(button) = &mut event {
            button.state.count = count;
        }
        self.host.pointer(event);
    }
    pub fn scroll(&mut self, x: f64, y: f64, dx: f64, dy: f64, mods: u8) {
        self.host.pointer(PointerEvent::Scroll(PointerScrollEvent {
            pointer: MOUSE,
            state: PointerState {
                position: PhysicalPosition::new(x, y),
                modifiers: modifiers(mods),
                ..Default::default()
            },
            delta: ScrollDelta::PixelDelta(PhysicalPosition::new(dx, dy)),
        }));
    }
    pub fn pinch(&mut self, x: f64, y: f64, delta: f32) {
        self.host
            .pointer(PointerEvent::Gesture(PointerGestureEvent {
                pointer: PointerInfo {
                    pointer_type: PointerType::Touch,
                    ..MOUSE
                },
                state: PointerState {
                    position: PhysicalPosition::new(x, y),
                    ..Default::default()
                },
                gesture: PointerGesture::Pinch(delta),
            }));
    }
    pub fn key(&mut self, down: bool, key: &str, code: &str, mods: u8, repeat: bool) {
        self.host.key(down, key, code, mods, repeat);
    }
    pub fn resize(&mut self, width: u32, height: u32, scale: f64) {
        if (width, height) != self.host.dimensions() {
            self.software_pixels = None;
        }
        self.host.resize(width, height, scale);
    }
    /// Advance widget timers and report whether painting or accessibility needs a new frame.
    pub fn advance_animation(&mut self, elapsed_ms: f64) -> bool {
        self.host.advance_animation(elapsed_ms)
    }

    /// Paint a CPU frame into the canvas while its pixels are borrowed from Wasm memory.
    pub fn paint_cpu(
        &mut self,
        context: &web_sys::CanvasRenderingContext2d,
        elapsed_ms: f64,
    ) -> Result<(), JsValue> {
        let (width, height) = self.host.dimensions();
        let mut scene = self.host.scene(elapsed_ms);
        let pixels = self
            .software_pixels
            .get_or_insert_with(|| RgbaImage::new(width, height));
        self.software
            .render_source_into(&mut scene, ImageBufferTarget::from_rgba_image(pixels))
            .map_err(|error| JsError::new(&error.to_string()))?;
        let image = web_sys::ImageData::new_with_u8_clamped_array_and_sh(
            wasm_bindgen::Clamped(&pixels.data),
            width,
            height,
        )?;
        context.put_image_data(&image, 0., 0.)
    }
    pub fn frame(&mut self, elapsed_ms: f64) -> Result<Vec<u8>, JsError> {
        let (width, height) = self.host.dimensions();
        let mut scene = self.host.scene(elapsed_ms);
        self.software
            .render_source(&mut scene, width, height)
            .map(|pixels| pixels.data)
            .map_err(|error| JsError::new(&error.to_string()))
    }
    pub fn access_action(&mut self, id: &str, kind: &str, anchor: usize, focus: usize) {
        self.host.access_action(id, kind, anchor, focus);
    }
    pub fn feedback(&mut self) -> String {
        self.host.feedback()
    }
    pub fn text(&mut self, kind: u8, text: String) {
        self.host.text(kind, text);
    }
    pub fn focus(&mut self, focused: bool) {
        self.host.focus(focused);
    }
    pub fn state(&self) -> Result<String, JsError> {
        self.host.state().map_err(|error| JsError::new(&error))
    }
    /// Open a UFO, `.lilufo`, or designspace bundle the page read: `ufo_name` when the folder is
    /// the font package itself.
    /// Returns an empty string, or the error.
    pub fn open_bundle(&mut self, ufo_name: Option<String>, bundle: &[u8]) -> String {
        self.host.open_bundle(ufo_name, bundle)
    }
    /// The files the page must write to save the font; empty when nothing can be saved.
    pub fn save_bundle(&mut self, into_new_folder: bool) -> Vec<u8> {
        self.host.save_bundle(into_new_folder)
    }
    /// Build a downloadable ZIP of the editable project, including unchanged files.
    pub fn source_zip(&mut self) -> Vec<u8> {
        self.host.source_zip()
    }
    /// Capture editable sources without acknowledging an explicit save or changing its destination.
    pub fn recovery_bundle(&mut self) -> Result<Vec<u8>, String> {
        self.host.recovery_bundle()
    }
    /// Current document revision as an exact JavaScript integer, including for a clean document.
    pub fn recovery_revision(&self) -> Option<f64> {
        let revision = self.host.recovery_revision()?;
        (revision < 1 << 53).then_some(revision as f64)
    }
    /// Capture changed GLIFs since this document's checkpoint, or request a full replacement.
    pub fn recovery_delta(&self, since: f64) -> Result<Option<Vec<u8>>, String> {
        if !(0.0..(1_u64 << 53) as f64).contains(&since) || since.fract() != 0.0 {
            return Ok(None);
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "verified exact JavaScript integer"
        )]
        self.host.recovery_delta(since as u64)
    }
    /// Restore the feature buffer and mark a reopened checkpoint as awaiting an explicit save.
    pub fn restore_draft(&mut self, master: usize, features: Option<String>) {
        self.host.restore_draft(master, features);
    }
    /// What became of an "open" or "save" request the page carried out.
    pub fn host_result(&mut self, kind: &str, ok: bool, message: &str) {
        self.host.host_result(kind, ok, message);
    }
}

/// Route a desktop file command to the page, or explain why the browser cannot run it.
///
/// Open and Save become host requests the page answers with the File System Access API.
/// Returns the status note to show, or `None` when the command runs in the widget tree.
pub(crate) fn intercept(
    action: crate::application::command::AppAction,
    modified: bool,
) -> Option<String> {
    use crate::application::command::AppAction as A;
    let (request, note) = match action {
        A::OpenFont if modified => {
            return Some("Save first (Ctrl+S), or reload the page to discard the changes".into());
        }
        A::OpenFont => (
            "open",
            "Choose a UFO or lilufo folder, or a folder with a designspace",
        ),
        A::Save => ("save", "Saving…"),
        A::SaveAs => ("save-as", "Saving an editable copy…"),
        A::DownloadSources => ("download", "Preparing editable sources…"),
        A::NewFont | A::RevertToSaved | A::Quit => {
            return Some("Use the desktop app for this command".into());
        }
        _ => return None,
    };
    HOST_REQUEST.set(Some(request));
    Some(note.into())
}
